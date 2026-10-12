use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use crate::checkout_form::{convert_checkout_form, CheckoutFormError, CheckoutFormPolicy};
use git2::{
    build::CheckoutBuilder, AttrCheckFlags, AttrValue, Cred, CredentialType, DiffOptions,
    Direction, ErrorCode, FetchOptions, MergeOptions, ObjectFormat as LibgitObjectFormat, Oid,
    PushOptions, Reference, RemoteCallbacks, Repository, RepositoryState as LibgitRepositoryState,
    ResetType, Signature, Sort, Status as LibgitStatus, StatusOptions, Time,
};

pub fn repository_from_remote_url(url: Option<&str>) -> Option<String> {
    let url = url?.trim();
    if url.is_empty() {
        return None;
    }

    let path = if let Some((scheme, remainder)) = url.split_once("://") {
        let valid_scheme = !scheme.is_empty()
            && scheme.chars().enumerate().all(|(index, character)| {
                if index == 0 {
                    character.is_ascii_alphabetic()
                } else {
                    character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
                }
            });
        if !valid_scheme {
            return None;
        }
        let (host, path) = remainder.split_once('/')?;
        if host.is_empty() {
            return None;
        }
        path
    } else {
        let colon = url.find(':')?;
        if colon == 0 || url[..colon].contains('/') {
            return None;
        }
        &url[colon + 1..]
    };

    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.len() < 2 {
        return None;
    }

    let name = segments[segments.len() - 1]
        .strip_suffix(".git")
        .unwrap_or(segments[segments.len() - 1]);
    if name.is_empty() {
        return None;
    }

    Some(format!("{}/{}", segments[segments.len() - 2], name))
}

pub fn rel_repo_path(abs_path: &Path, repo_root: &Path) -> String {
    let path_components: Vec<_> = abs_path.components().collect();
    let root_components: Vec<_> = repo_root.components().collect();
    let common = root_components
        .iter()
        .zip(path_components.iter())
        .take_while(|(root, path)| path_components_equal(root, path))
        .count();

    let mut relative = Vec::new();
    for component in &root_components[common..] {
        if matches!(component, Component::Normal(_)) {
            relative.push(String::from(".."));
        }
    }
    for component in &path_components[common..] {
        match component {
            Component::Normal(value) => relative.push(value.to_string_lossy().into_owned()),
            Component::ParentDir => relative.push(String::from("..")),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    relative.join("/")
}

fn path_components_equal(left: &Component<'_>, right: &Component<'_>) -> bool {
    match (left, right) {
        (Component::Prefix(_), Component::Prefix(_))
        | (Component::RootDir, Component::RootDir)
        | (Component::CurDir, Component::CurDir)
        | (Component::ParentDir, Component::ParentDir)
        | (Component::Normal(_), Component::Normal(_)) => {
            #[cfg(windows)]
            {
                left.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&right.as_os_str().to_string_lossy())
            }
            #[cfg(not(windows))]
            {
                left == right
            }
        }
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub enum ChangeKind {
    New,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct WorktreeEntry {
    pub path: String,
    pub staged: Vec<ChangeKind>,
    pub worktree: Vec<ChangeKind>,
    pub conflicted: bool,
    pub ignored: bool,
}

pub(crate) fn staged_index_issue(status: LibgitStatus) -> Option<&'static str> {
    if status.contains(LibgitStatus::CONFLICTED) {
        return Some("conflicted");
    }
    if !status.intersects(
        LibgitStatus::INDEX_NEW
            | LibgitStatus::INDEX_MODIFIED
            | LibgitStatus::INDEX_DELETED
            | LibgitStatus::INDEX_RENAMED
            | LibgitStatus::INDEX_TYPECHANGE,
    ) {
        return None;
    }
    // Status deltas describe staging, not permission to discard an index snapshot.
    if status.intersects(LibgitStatus::INDEX_TYPECHANGE | LibgitStatus::WT_TYPECHANGE) {
        Some("staged-typechange")
    } else if status.contains(LibgitStatus::INDEX_DELETED) {
        Some("staged-delete")
    } else if status.intersects(
        LibgitStatus::WT_NEW
            | LibgitStatus::WT_MODIFIED
            | LibgitStatus::WT_DELETED
            | LibgitStatus::WT_RENAMED,
    ) {
        Some("staged-and-worktree")
    } else {
        Some("staged")
    }
}

pub(crate) fn staged_index_detail(path: &str, issue: &str) -> String {
    format!(
        "{path}: Git index state is {issue}. Run 'sd doctor fix' to back up the index and unstage this path without changing worktree files."
    )
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub head: Option<Oid>,
    pub branch: Option<String>,
    pub detached: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitReference {
    pub name: String,
    pub target: Option<Oid>,
    pub symbolic_target: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitRemote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitConfigEntry {
    pub key: String,
    pub value: Option<String>,
    pub source_path: PathBuf,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct TagSignature {
    pub name: String,
    pub email: String,
    pub timestamp_seconds: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct GitSignature {
    pub name: String,
    pub email: String,
    pub timestamp_seconds: i64,
    pub offset_minutes: i32,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitCommit {
    pub oid: Oid,
    pub parent_oids: Vec<Oid>,
    pub message: String,
    pub summary: String,
    pub author: GitSignature,
    pub committer: GitSignature,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitBlameEntry {
    pub line: usize,
    pub commit: Oid,
    pub author: GitSignature,
    pub summary: String,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitTreeEntry {
    pub path: String,
    pub oid: Oid,
    pub mode: i32,
    pub kind: Option<git2::ObjectType>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum GitFileMode {
    Regular,
    Executable,
    Symlink,
    Directory,
    Missing,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum GitCommitFile {
    Upsert {
        path: PathBuf,
        contents: Vec<u8>,
        mode: i32,
    },
    Delete {
        path: PathBuf,
    },
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitObjectEntry {
    pub oid: Oid,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitIndexEntry {
    pub path: String,
    pub oid: Oid,
    pub mode: i32,
    pub stage: i32,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitMergeSide {
    pub oid: Option<Oid>,
    pub mode: Option<i32>,
    pub bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitMergeConflict {
    pub path: String,
    pub base: GitMergeSide,
    pub ours: GitMergeSide,
    pub theirs: GitMergeSide,
    pub marker_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitMergeWrite {
    pub path: String,
    pub oid: Option<Oid>,
    pub bytes: Option<Vec<u8>>,
    pub mode: Option<i32>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitMergeResult {
    pub partial_tree: Oid,
    pub writes: Vec<GitMergeWrite>,
    pub conflicts: Vec<GitMergeConflict>,
    pub touched_paths: Vec<String>,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitDiffEntry {
    pub status: git2::Delta,
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub old_oid: Option<Oid>,
    pub new_oid: Option<Oid>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GitAuthenticationError {
    Provider,
}

impl fmt::Display for GitAuthenticationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider => write!(formatter, "credential provider rejected the request"),
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
pub enum GitCredential {
    Default,
    Username {
        username: String,
    },
    UsernamePassword {
        username: String,
        password: String,
    },
    SshKey {
        username: String,
        public_key: Option<PathBuf>,
        private_key: PathBuf,
        passphrase: Option<String>,
    },
}

pub type GitCredentialDescription = GitCredential;

pub type GitCredentialCallback = dyn FnMut(&str, Option<&str>, CredentialType) -> Result<GitCredential, GitAuthenticationError>
    + 'static;

impl fmt::Debug for GitCredential {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => formatter.write_str("Default"),
            Self::Username { username } => formatter
                .debug_struct("Username")
                .field("username", username)
                .finish(),
            Self::UsernamePassword { username, .. } => formatter
                .debug_struct("UsernamePassword")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Self::SshKey {
                username,
                public_key,
                private_key,
                ..
            } => formatter
                .debug_struct("SshKey")
                .field("username", username)
                .field("public_key", public_key)
                .field("private_key", private_key)
                .field("passphrase", &"<redacted>")
                .finish(),
        }
    }
}

pub struct GitCredentialProvider {
    callback: Box<GitCredentialCallback>,
}

impl GitCredentialProvider {
    pub fn new<F>(callback: F) -> Self
    where
        F: FnMut(
                &str,
                Option<&str>,
                CredentialType,
            ) -> Result<GitCredential, GitAuthenticationError>
            + 'static,
    {
        Self {
            callback: Box::new(callback),
        }
    }

    pub fn provide(
        &mut self,
        url: &str,
        username: Option<&str>,
        allowed_types: CredentialType,
    ) -> Result<GitCredential, GitRepositoryError> {
        self.provide_details(url, username, allowed_types)
            .map_err(GitRepositoryError::Authentication)
    }

    fn provide_details(
        &mut self,
        url: &str,
        username: Option<&str>,
        allowed_types: CredentialType,
    ) -> Result<GitCredential, GitErrorDetails> {
        (self.callback)(url, username, allowed_types).map_err(|_| GitErrorDetails {
            code: "CredentialProvider".to_owned(),
            message: "credential provider rejected the request".to_owned(),
        })
    }
}

impl GitCredential {
    pub fn to_libgit_credential(&self) -> Result<Cred, GitRepositoryError> {
        self.to_libgit_credential_details()
            .map_err(GitRepositoryError::Authentication)
    }

    fn to_libgit_credential_details(&self) -> Result<Cred, GitErrorDetails> {
        let result = match self {
            Self::Default => Cred::default(),
            Self::Username { username } => Cred::username(username),
            Self::UsernamePassword { username, password } => {
                Cred::userpass_plaintext(username, password)
            }
            Self::SshKey {
                username,
                public_key,
                private_key,
                passphrase,
            } => Cred::ssh_key(
                username,
                public_key.as_deref(),
                private_key,
                passphrase.as_deref(),
            ),
        };
        result.map_err(|_| GitErrorDetails {
            code: "CredentialConstruction".to_owned(),
            message: "could not construct the requested credential".to_owned(),
        })
    }
}

#[derive(Debug)]
pub enum GitRepositoryError {
    Discover(GitErrorDetails),
    Head(GitErrorDetails),
    Status(GitErrorDetails),
    Index(GitErrorDetails),
    Rollback(GitErrorDetails),
    Reference(GitErrorDetails),
    Remote(GitErrorDetails),
    Authentication(GitErrorDetails),
    Config(GitErrorDetails),
    Attributes(GitErrorDetails),
    CheckoutForm(CheckoutFormError),
    InvalidInput(GitErrorDetails),
    NonUtf8Path,
    UnsupportedObjectFormat { format: ObjectFormat },
}

impl fmt::Display for GitRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discover(error) => write!(formatter, "could not discover repository: {error}"),
            Self::Head(error) => write!(formatter, "could not read repository HEAD: {error}"),
            Self::Status(error) => write!(formatter, "could not read worktree status: {error}"),
            Self::Index(error) => write!(formatter, "could not update repository index: {error}"),
            Self::Rollback(error) => {
                write!(formatter, "could not roll back repository index: {error}")
            }
            Self::Reference(error) => {
                write!(formatter, "could not update repository references: {error}")
            }
            Self::Remote(error) => write!(formatter, "could not read repository remotes: {error}"),
            Self::Authentication(error) => {
                write!(formatter, "remote authentication failed: {error}")
            }
            Self::Config(error) => write!(formatter, "could not read repository config: {error}"),
            Self::Attributes(error) => {
                write!(formatter, "could not read repository attributes: {error}")
            }
            Self::CheckoutForm(error) => {
                write!(formatter, "could not resolve checkout form policy: {error}")
            }
            Self::InvalidInput(error) => write!(formatter, "invalid repository input: {error}"),
            Self::NonUtf8Path => write!(formatter, "repository returned a non-UTF-8 path"),
            Self::UnsupportedObjectFormat { format } => {
                write!(
                    formatter,
                    "unsupported repository object format: {format:?}"
                )
            }
        }
    }
}

impl std::error::Error for GitRepositoryError {}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitErrorDetails {
    pub code: String,
    pub message: String,
}

impl fmt::Display for GitErrorDetails {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.message, self.code)
    }
}

#[cfg(test)]
mod repository_from_remote_url_tests {
    use super::repository_from_remote_url;

    #[test]
    fn parses_supported_remote_url_forms() {
        let cases = [
            (
                Some("https://github.com/owner/repository"),
                Some("owner/repository"),
            ),
            (
                Some("ssh://git@github.com/owner/repository.git"),
                Some("owner/repository"),
            ),
            (
                Some("git://github.com/owner/repository"),
                Some("owner/repository"),
            ),
            (
                Some("git@github.com:owner/repository.git"),
                Some("owner/repository"),
            ),
            (
                Some("https://github.com/owner/repository/"),
                Some("owner/repository"),
            ),
            (
                Some("https://github.com/group/owner/repository.git"),
                Some("owner/repository"),
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(repository_from_remote_url(input).as_deref(), expected);
        }
    }

    #[test]
    fn returns_none_for_missing_empty_host_only_and_malformed_inputs() {
        let cases = [
            None,
            Some(""),
            Some("   "),
            Some("https://github.com"),
            Some("https://github.com/owner"),
            Some("https:///owner/repository"),
            Some("git@github.com:"),
            Some("not-a-url"),
        ];

        for input in cases {
            assert_eq!(repository_from_remote_url(input), None);
        }
    }
}

#[cfg(test)]
mod rel_repo_path_tests {
    use super::rel_repo_path;
    use std::path::Path;

    #[test]
    fn matches_typescript_path_relative_for_same_volume_paths() {
        let repo_root = Path::new(r"C:\workspace\repo");
        let cases = [
            (r"C:\workspace\repo", ""),
            (r"C:\workspace\repo\file.ts", "file.ts"),
            (
                r"C:\workspace\repo\src\generated\file.ts",
                "src/generated/file.ts",
            ),
            (r"C:\workspace\sibling\file.ts", "../sibling/file.ts"),
            (r"C:\outside\file.ts", "../../outside/file.ts"),
        ];

        for (path, expected) in cases {
            assert_eq!(rel_repo_path(Path::new(path), repo_root), expected);
        }
    }
}

#[derive(Debug)]
pub struct IndexRollback {
    path: PathBuf,
    prior_entry: Option<git2::IndexEntry>,
    repository_git_dir: PathBuf,
    expected_entry: git2::IndexEntry,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum RepositoryState {
    Clean,
    Merge,
    Revert,
    RevertSequence,
    CherryPick,
    CherryPickSequence,
    Bisect,
    Rebase,
    RebaseInteractive,
    RebaseMerge,
    ApplyMailbox,
    ApplyMailboxOrRebase,
}

#[derive(Debug)]
pub struct RepositoryInfo {
    pub git_dir: PathBuf,
    pub common_git_dir: PathBuf,
    pub worktree: Option<PathBuf>,
    pub bare: bool,
    pub object_format: ObjectFormat,
    pub head: Option<String>,
    pub head_name: Option<String>,
    pub detached: bool,
    pub state: RepositoryState,
}

pub struct GitRepository {
    _repository: Repository,
    info: RepositoryInfo,
}

impl GitRepository {
    pub fn discover<P: AsRef<Path>>(path: P) -> Result<Self, GitRepositoryError> {
        let repository = Repository::discover(path)
            .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
        let config_path = repository.commondir().join("config");
        let config = git2::Config::open(&config_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let configured_object_format = match config.get_string("extensions.objectFormat") {
            Ok(value) => Some(value),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let object_format = match configured_object_format.as_deref() {
            Some("sha256") => ObjectFormat::Sha256,
            _ => match repository.object_format() {
                LibgitObjectFormat::Sha1 => ObjectFormat::Sha1,
                _ => ObjectFormat::Sha256,
            },
        };
        Self::validate_object_format(object_format)?;
        let (head, head_name, detached) = match repository.head() {
            Ok(reference) => {
                let detached = repository
                    .head_detached()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                let name = reference_name(&reference)?;
                (
                    reference.target().map(|oid| oid.to_string()),
                    (!detached).then_some(name),
                    detached,
                )
            }
            Err(error) if error.code() == ErrorCode::UnbornBranch => {
                let head_reference = repository
                    .find_reference("HEAD")
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                (
                    None,
                    head_reference
                        .symbolic_target()
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?
                        .map(str::to_owned),
                    false,
                )
            }
            Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
        };
        let info = RepositoryInfo {
            git_dir: repository.path().to_path_buf(),
            common_git_dir: repository.commondir().to_path_buf(),
            worktree: repository.workdir().map(Path::to_path_buf),
            bare: repository.is_bare(),
            object_format,
            head,
            head_name,
            detached,
            state: map_repository_state(repository.state()),
        };
        Ok(Self {
            _repository: repository,
            info,
        })
    }

    pub fn info(&self) -> &RepositoryInfo {
        &self.info
    }

    pub fn clone_repository<P: AsRef<Path>>(
        url: &str,
        destination: P,
    ) -> Result<Self, GitRepositoryError> {
        if url.trim().is_empty() {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "EmptyCloneSource".to_owned(),
                message: "clone source must not be empty".to_owned(),
            }));
        }
        Repository::clone(url, destination.as_ref())
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        Self::discover(destination)
    }

    pub fn connect_origin(&self, url: &str) -> Result<(), GitRepositoryError> {
        if url.trim().is_empty() {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "EmptyOriginUrl".to_owned(),
                message: "origin URL must not be empty".to_owned(),
            }));
        }
        if self._repository.find_remote("origin").is_ok() {
            self._repository
                .remote_set_url("origin", url)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        } else {
            self._repository
                .remote("origin", url)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        }
        Ok(())
    }

    pub fn checkout_path_at<P: AsRef<Path>>(
        &self,
        target: Oid,
        path: P,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let exists = tree.get_path(path).is_ok();
        let mut checkout = CheckoutBuilder::new();
        checkout.force().update_index(true).path(path);
        self._repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        if !exists {
            let worktree_path = self
                ._repository
                .workdir()
                .ok_or_else(|| {
                    GitRepositoryError::InvalidInput(GitErrorDetails {
                        code: "MissingWorktree".to_owned(),
                        message: "repository has no worktree".to_owned(),
                    })
                })?
                .join(path);
            match std::fs::symlink_metadata(&worktree_path) {
                Ok(metadata)
                    if metadata.file_type().is_file() || metadata.file_type().is_symlink() =>
                {
                    std::fs::remove_file(&worktree_path).map_err(|error| {
                        GitRepositoryError::Head(GitErrorDetails {
                            code: format!("Io({:?})", error.kind()),
                            message: format!(
                                "could not remove rewound path {}: {error}",
                                worktree_path.display()
                            ),
                        })
                    })?;
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(GitRepositoryError::Head(GitErrorDetails {
                        code: format!("Io({:?})", error.kind()),
                        message: format!(
                            "could not inspect rewound path {}: {error}",
                            worktree_path.display()
                        ),
                    }));
                }
            }
            let mut index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .remove_path(path)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        Ok(())
    }

    pub fn local_config_value(&self, key: &str) -> Result<Option<String>, GitRepositoryError> {
        let config_path = self._repository.commondir().join("config");
        let config = git2::Config::open(&config_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        match config.get_string(key) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(GitRepositoryError::Config(error_details(error))),
        }
    }

    pub fn config_value(&self, key: &str) -> Result<Option<String>, GitRepositoryError> {
        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        match config.get_string(key) {
            Ok(value) => Ok(Some(value)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(GitRepositoryError::Config(error_details(error))),
        }
    }

    pub fn origin_url(&self) -> Result<Option<String>, GitRepositoryError> {
        self.local_config_value("remote.origin.url")
    }

    pub fn upstream_reference(&self) -> Result<Option<String>, GitRepositoryError> {
        let Some(head_name) = self.info.head_name.as_deref() else {
            return Ok(None);
        };
        let Some(branch_name) = head_name.strip_prefix("refs/heads/") else {
            return Ok(None);
        };
        let branch = match self
            ._repository
            .find_branch(branch_name, git2::BranchType::Local)
        {
            Ok(branch) => branch,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        let remote = self.local_config_value(&format!("branch.{branch_name}.remote"))?;
        let configured_name = match branch.upstream() {
            Ok(upstream) => upstream
                .name()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
                .map(|name| {
                    name.map(|name| {
                        if name.starts_with("refs/") {
                            name.to_owned()
                        } else if remote.as_deref() == Some(".") {
                            format!("refs/heads/{name}")
                        } else if let Some(remote) = remote.as_deref() {
                            let branch_name =
                                name.strip_prefix(&format!("{remote}/")).unwrap_or(name);
                            format!("refs/remotes/{remote}/{branch_name}")
                        } else {
                            format!("refs/remotes/{name}")
                        }
                    })
                })?,
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        if configured_name.is_some() {
            return Ok(configured_name);
        }
        let merge = self.local_config_value(&format!("branch.{branch_name}.merge"))?;
        match (remote.as_deref(), merge.as_deref()) {
            (Some("."), Some(merge)) if merge.starts_with("refs/") => Ok(Some(merge.to_owned())),
            (Some(remote), Some(merge)) if merge.starts_with("refs/heads/") => Ok(Some(format!(
                "refs/remotes/{remote}/{}",
                merge.trim_start_matches("refs/heads/")
            ))),
            _ => Ok(None),
        }
    }

    pub fn checkout_form_policy<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<CheckoutFormPolicy, GitRepositoryError> {
        self.checkout_form_policy_with_flags(path.as_ref(), AttrCheckFlags::default())
    }

    fn checkout_form_policy_with_flags(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
    ) -> Result<CheckoutFormPolicy, GitRepositoryError> {
        validate_checkout_form_path(path)?;

        let encoding =
            checkout_form_attribute(&self._repository, path, "working-tree-encoding", flags)?;
        match encoding {
            AttrValue::Unspecified | AttrValue::False => {}
            AttrValue::True => {
                return Err(GitRepositoryError::CheckoutForm(
                    CheckoutFormError::UnsupportedAttribute {
                        attribute: "working-tree-encoding".to_owned(),
                        value: "true".to_owned(),
                    },
                ));
            }
            AttrValue::String(encoding) => {
                return Err(GitRepositoryError::CheckoutForm(
                    CheckoutFormError::UnsupportedAttribute {
                        attribute: "working-tree-encoding".to_owned(),
                        value: encoding.to_owned(),
                    },
                ));
            }
            AttrValue::Bytes(encoding) => {
                return Err(malformed_checkout_attribute_bytes(
                    "working-tree-encoding",
                    encoding,
                ));
            }
        }

        // A diff driver selects presentation only. It does not change the blob or the worktree bytes.
        let diff = checkout_form_attribute(&self._repository, path, "diff", flags)?;
        match diff {
            AttrValue::Unspecified | AttrValue::False | AttrValue::True | AttrValue::String(_) => {}
            AttrValue::Bytes(diff) => {
                return Err(malformed_checkout_attribute_bytes("diff", diff));
            }
        }

        let filter = checkout_form_attribute(&self._repository, path, "filter", flags)?;
        match filter {
            AttrValue::Unspecified | AttrValue::False => {}
            AttrValue::True => {
                return Err(GitRepositoryError::CheckoutForm(
                    CheckoutFormError::UnsupportedFilter {
                        filter: "true".to_owned(),
                    },
                ));
            }
            AttrValue::String(filter) => {
                return Err(GitRepositoryError::CheckoutForm(
                    CheckoutFormError::UnsupportedFilter {
                        filter: filter.to_owned(),
                    },
                ));
            }
            AttrValue::Bytes(filter) => {
                return Err(malformed_checkout_attribute_bytes("filter", filter));
            }
        }

        let eol = checkout_form_attribute(&self._repository, path, "eol", flags)?;
        match eol {
            AttrValue::Unspecified => {}
            AttrValue::False => return Ok(CheckoutFormPolicy::Preserve),
            AttrValue::True => return Err(malformed_checkout_attribute("eol", "true")),
            AttrValue::String(eol) => match eol.to_ascii_lowercase().as_str() {
                "lf" => return Ok(CheckoutFormPolicy::Lf),
                "crlf" => return Ok(CheckoutFormPolicy::Crlf),
                _ => return Err(malformed_checkout_attribute("eol", eol)),
            },
            AttrValue::Bytes(eol) => return Err(malformed_checkout_attribute_bytes("eol", eol)),
        }

        let text = checkout_form_attribute(&self._repository, path, "text", flags)?;
        match text {
            AttrValue::Unspecified | AttrValue::True => {}
            AttrValue::False => return Ok(CheckoutFormPolicy::Preserve),
            AttrValue::String(text) => match text.to_ascii_lowercase().as_str() {
                "false" | "auto" | "true" => {
                    if text.eq_ignore_ascii_case("false") {
                        return Ok(CheckoutFormPolicy::Preserve);
                    }
                }
                _ => return Err(malformed_checkout_attribute("text", text)),
            },
            AttrValue::Bytes(text) => {
                return Err(malformed_checkout_attribute_bytes("text", text));
            }
        }

        self.checkout_form_config_policy()
    }

    fn checkout_form_config_policy(&self) -> Result<CheckoutFormPolicy, GitRepositoryError> {
        let autocrlf = self.local_config_value("core.autocrlf")?;
        let eol = self.local_config_value("core.eol")?;

        let eol_policy = match eol {
            None => None,
            Some(value) => match value.to_ascii_lowercase().as_str() {
                "lf" => Some(CheckoutFormPolicy::Lf),
                "crlf" => Some(CheckoutFormPolicy::Crlf),
                "native" => Some(if cfg!(windows) {
                    CheckoutFormPolicy::Crlf
                } else {
                    CheckoutFormPolicy::Lf
                }),
                _ => return Err(malformed_checkout_config("core.eol", &value)),
            },
        };

        match autocrlf {
            None => Ok(eol_policy.unwrap_or(CheckoutFormPolicy::Preserve)),
            Some(value) => match value.to_ascii_lowercase().as_str() {
                "true" => Ok(CheckoutFormPolicy::Crlf),
                "input" => Ok(CheckoutFormPolicy::Lf),
                "false" => Ok(eol_policy.unwrap_or(CheckoutFormPolicy::Preserve)),
                _ => Err(malformed_checkout_config("core.autocrlf", &value)),
            },
        }
    }

    pub fn local_config_entry(
        &self,
        key: &str,
    ) -> Result<Option<GitConfigEntry>, GitRepositoryError> {
        let source_path = self._repository.commondir().join("config");
        let config = git2::Config::open(&source_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let entry = match config.get_entry(key) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let entry_key = entry.name_bytes();
        if entry_key.is_empty() {
            return Err(invalid_config_entry_error("entry key is missing"));
        }
        let entry_key = std::str::from_utf8(entry_key)
            .map(str::to_owned)
            .map_err(|_| invalid_config_entry_error("entry key is not valid UTF-8"))?;
        let value = if entry.has_value() {
            Some(
                entry
                    .value()
                    .map_err(|error| GitRepositoryError::Config(error_details(error)))?
                    .to_owned(),
            )
        } else {
            None
        };

        Ok(Some(GitConfigEntry {
            key: entry_key,
            value,
            source_path,
        }))
    }

    pub fn local_config_entries(&self) -> Result<Vec<GitConfigEntry>, GitRepositoryError> {
        let source_path = self._repository.commondir().join("config");
        let metadata = std::fs::metadata(&source_path)
            .map_err(|error| config_file_error(&source_path, error))?;
        if !metadata.is_file() {
            return Err(invalid_config_entry_error(
                "repository config path is not a regular file",
            ));
        }
        let config = git2::Config::open(&source_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let entries = config
            .entries(None)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let mut entries_by_key = BTreeMap::new();

        let mut entries = entries;
        while let Some(entry) = entries.next() {
            let entry = entry.map_err(|error| GitRepositoryError::Config(error_details(error)))?;
            let entry_key = entry.name_bytes();
            if entry_key.is_empty() {
                return Err(invalid_config_entry_error("entry key is missing"));
            }
            let key = std::str::from_utf8(entry_key)
                .map(str::to_ascii_lowercase)
                .map_err(|_| invalid_config_entry_error("entry key is not valid UTF-8"))?;
            let value = if entry.has_value() {
                Some(
                    entry
                        .value()
                        .map_err(|error| GitRepositoryError::Config(error_details(error)))?
                        .to_owned(),
                )
            } else {
                None
            };
            entries_by_key.insert(
                key.clone(),
                GitConfigEntry {
                    key,
                    value,
                    source_path: source_path.clone(),
                },
            );
        }

        Ok(entries_by_key.into_values().collect())
    }

    pub fn set_local_config_value(&self, key: &str, value: &str) -> Result<(), GitRepositoryError> {
        let source_path = self._repository.commondir().join("config");
        let metadata = std::fs::metadata(&source_path)
            .map_err(|error| config_file_error(&source_path, error))?;
        if !metadata.is_file() {
            return Err(invalid_config_entry_error(
                "repository config path is not a regular file",
            ));
        }
        let mut config = git2::Config::open(&source_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        config
            .set_str(key, value)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        Ok(())
    }

    pub fn unset_local_config_value(&self, key: &str) -> Result<(), GitRepositoryError> {
        let source_path = self._repository.commondir().join("config");
        let metadata = std::fs::metadata(&source_path)
            .map_err(|error| config_file_error(&source_path, error))?;
        if !metadata.is_file() {
            return Err(invalid_config_entry_error(
                "repository config path is not a regular file",
            ));
        }
        let mut config = git2::Config::open(&source_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        match config.remove(key) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(GitRepositoryError::Config(error_details(error))),
        }
    }

    pub fn list_references(&self, prefix: &str) -> Result<Vec<GitReference>, GitRepositoryError> {
        if prefix.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferencePrefix",
                "reference prefix must not be empty",
            ));
        }

        let references = self
            ._repository
            .references()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            if name.starts_with(prefix) {
                result.push(reference_value(&reference, name)?);
            }
        }
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }

    pub fn remote_branches_containing(
        &self,
        commit: Oid,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let references = self
            ._repository
            .references_glob("refs/remotes/*")
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            let Some(target) = reference.target() else {
                continue;
            };
            if target == commit
                || self
                    ._repository
                    .graph_descendant_of(target, commit)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                result.push(name);
            }
        }
        result.sort();
        Ok(result)
    }

    pub fn merge_base(&self, left: Oid, right: Oid) -> Result<Oid, GitRepositoryError> {
        self.commit_start(left)?;
        self.commit_start(right)?;
        self._repository
            .merge_base(left, right)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn merge_commits(
        &self,
        base: Oid,
        ours: Oid,
        theirs: Oid,
    ) -> Result<GitMergeResult, GitRepositoryError> {
        let base_tree = self
            .commit_start(base)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let ours_tree = self
            .commit_start(ours)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let theirs_tree = self
            .commit_start(theirs)?
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let base_entries = self.list_tree(base)?;
        let ours_entries = self.list_tree(ours)?;
        let theirs_entries = self.list_tree(theirs)?;
        let base_map = base_entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<BTreeMap<_, _>>();
        let ours_map = ours_entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<BTreeMap<_, _>>();
        let theirs_map = theirs_entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry))
            .collect::<BTreeMap<_, _>>();
        let mut touched_paths = BTreeSet::new();
        for path in base_map
            .keys()
            .chain(ours_map.keys())
            .chain(theirs_map.keys())
        {
            let base_identity = base_map.get(path).map(tree_entry_identity);
            let ours_identity = ours_map.get(path).map(tree_entry_identity);
            let theirs_identity = theirs_map.get(path).map(tree_entry_identity);
            if base_identity != ours_identity || base_identity != theirs_identity {
                if directory_only_path(base_map.get(path), ours_map.get(path), theirs_map.get(path))
                {
                    continue;
                }
                touched_paths.insert(path.clone());
            }
        }

        let options = MergeOptions::new();
        let mut merge_index = self
            ._repository
            .merge_trees(&base_tree, &ours_tree, &theirs_tree, Some(&options))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

        let conflict_specs = merge_index
            .conflicts()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?
            .map(|conflict| {
                let conflict =
                    conflict.map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                let path = conflict
                    .our
                    .as_ref()
                    .or(conflict.their.as_ref())
                    .or(conflict.ancestor.as_ref())
                    .ok_or_else(|| {
                        GitRepositoryError::Index(GitErrorDetails {
                            code: "MalformedConflict".to_owned(),
                            message: "libgit2 returned a conflict without an index path".to_owned(),
                        })
                    })?
                    .path
                    .as_slice();
                let path = std::str::from_utf8(path)
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                Ok((path, conflict.ancestor, conflict.our, conflict.their))
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;

        let conflict_paths = conflict_specs
            .iter()
            .map(|(path, _, _, _)| path.clone())
            .collect::<BTreeSet<_>>();
        let mut conflicts = Vec::new();
        for (path, ancestor, our, their) in &conflict_specs {
            let base_side = merge_index_side(self, ancestor.as_ref())?;
            let ours_side = merge_index_side(self, our.as_ref())?;
            let theirs_side = merge_index_side(self, their.as_ref())?;
            conflicts.push(GitMergeConflict {
                path: path.clone(),
                marker_bytes: merge_marker_bytes(
                    ours_side.bytes.as_deref(),
                    theirs_side.bytes.as_deref(),
                ),
                base: base_side,
                ours: ours_side,
                theirs: theirs_side,
            });
        }

        let mut writes = Vec::new();
        for entry in merge_index.iter() {
            let path = std::str::from_utf8(&entry.path)
                .map(str::to_owned)
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            let stage = ((entry.flags >> 12) & 0x3) as i32;
            if stage != 0 || !touched_paths.contains(&path) || conflict_paths.contains(&path) {
                continue;
            }
            writes.push(GitMergeWrite {
                path,
                oid: Some(entry.id),
                bytes: Some(self.read_blob(entry.id)?),
                mode: Some(entry.mode as i32),
            });
        }
        for path in &touched_paths {
            if writes.iter().any(|write| write.path == *path) || conflict_paths.contains(path) {
                continue;
            }
            writes.push(GitMergeWrite {
                path: path.clone(),
                oid: None,
                bytes: None,
                mode: None,
            });
        }
        writes.sort_by(|left, right| left.path.cmp(&right.path));

        if !conflicts.is_empty() {
            let mut partial_index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            partial_index
                .read_tree(&ours_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in merge_index.iter() {
                let stage = ((entry.flags >> 12) & 0x3) as i32;
                if stage == 0 {
                    partial_index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            for conflict in &conflicts {
                if conflict.theirs.oid.is_none() {
                    partial_index
                        .remove_path(Path::new(&conflict.path))
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            let partial_tree = partial_index
                .write_tree_to(&self._repository)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            return Ok(GitMergeResult {
                partial_tree,
                writes,
                conflicts,
                touched_paths: touched_paths.into_iter().collect(),
            });
        }

        let partial_tree = merge_index
            .write_tree_to(&self._repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(GitMergeResult {
            partial_tree,
            writes,
            conflicts,
            touched_paths: touched_paths.into_iter().collect(),
        })
    }

    pub fn is_ancestor(&self, ancestor: Oid, descendant: Oid) -> Result<bool, GitRepositoryError> {
        self.commit_start(ancestor)?;
        self.commit_start(descendant)?;
        if ancestor == descendant {
            return Ok(true);
        }
        self._repository
            .graph_descendant_of(descendant, ancestor)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn rev_list_count(&self, from: Oid, to: Oid) -> Result<usize, GitRepositoryError> {
        self.commit_start(from)?;
        self.commit_start(to)?;
        if from == to {
            return Ok(0);
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(from)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(to)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk.try_fold(0, |count, oid| {
            oid.map(|_| count + 1)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        })
    }

    pub fn commit_range(&self, from: Oid, to: Oid) -> Result<Vec<Oid>, GitRepositoryError> {
        self.commit_start(from)?;
        self.commit_start(to)?;
        if from == to {
            return Ok(Vec::new());
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(from)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(to)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .map(|oid| oid.map_err(|error| GitRepositoryError::Reference(error_details(error))))
            .collect()
    }

    pub fn list_remotes(&self) -> Result<Vec<GitRemote>, GitRepositoryError> {
        let remote_names = self
            ._repository
            .remotes()
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let mut result = Vec::new();
        for remote_name in remote_names.iter() {
            let remote_name = remote_name
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?
                .ok_or_else(|| {
                    non_utf8_remote_metadata_error("name", "remote name is not valid UTF-8")
                })?;
            let remote = self
                ._repository
                .find_remote(remote_name)
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            let fetch_url = remote_metadata_text(remote.url_bytes(), "fetch URL", remote_name)?;
            let push_url = remote
                .pushurl_bytes()
                .map(|push_url| remote_metadata_text(push_url, "push URL", remote_name))
                .transpose()?;
            result.push(GitRemote {
                name: remote_name.to_owned(),
                fetch_url,
                push_url,
            });
        }
        result.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(result)
    }

    pub fn fetch_remote(
        &self,
        remote_name: &str,
        refspecs: &[&str],
    ) -> Result<Option<Oid>, GitRepositoryError> {
        let provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Fetch)?;
        self.fetch_remote_authenticated(remote_name, refspecs, provider)
    }

    pub fn fetch_remote_authenticated(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        provider: Option<GitCredentialProvider>,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let mut remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        fetch_remote_with_provider(&mut remote, refspecs, provider)?;

        let mut fetched_target = None;
        match self._repository.fetchhead_foreach(|_, _, oid, _| {
            fetched_target = Some(*oid);
            false
        }) {
            Ok(()) => Ok(fetched_target),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(GitRepositoryError::Remote(error_details(error))),
        }
    }

    pub fn push_remote(
        &self,
        remote_name: &str,
        refspecs: &[&str],
    ) -> Result<(), GitRepositoryError> {
        let provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Push)?;
        self.push_remote_authenticated(remote_name, refspecs, provider)
    }

    pub fn push_remote_authenticated(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        provider: Option<GitCredentialProvider>,
    ) -> Result<(), GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let mut remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        push_remote_with_provider(&mut remote, refspecs, provider)
    }

    fn configured_credential_provider_for_remote(
        &self,
        remote_name: &str,
        direction: Direction,
    ) -> Result<Option<GitCredentialProvider>, GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let remote_url = match direction {
            Direction::Fetch => remote.url().map(Some),
            Direction::Push => remote.pushurl().and_then(|push_url| match push_url {
                Some(url) => Ok(Some(url)),
                None => remote.url().map(Some),
            }),
        }
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        if !remote_url.map(is_https_remote_url).unwrap_or(false) {
            return Ok(None);
        }

        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        Ok(Some(git_config_credential_provider(config)))
    }

    pub fn prune_remote(&self, remote_name: &str) -> Result<(), GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let mut remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        remote
            .connect(Direction::Fetch)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        remote
            .prune(None)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        remote
            .disconnect()
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        Ok(())
    }

    pub fn list_tags(&self, pattern: Option<&str>) -> Result<Vec<String>, GitRepositoryError> {
        let glob = match pattern {
            Some(pattern) => format!("refs/tags/{pattern}"),
            None => "refs/tags/*".to_owned(),
        };
        let references = self
            ._repository
            .references_glob(&glob)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = Vec::new();
        for reference in references {
            let reference =
                reference.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let name = reference_name(&reference)?;
            if let Some(short_name) = name.strip_prefix("refs/tags/") {
                result.push(short_name.to_owned());
            }
        }
        result.sort();
        Ok(result)
    }

    pub fn resolve_reference(&self, name: &str) -> Result<GitReference, GitRepositoryError> {
        if name.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferenceName",
                "reference name must not be empty",
            ));
        }

        let reference = self._repository.find_reference(name).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_reference_error(name)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let reference_name = reference_name(&reference)?;
        reference_value(&reference, reference_name)
    }

    pub fn delete_reference(
        &self,
        name: &str,
        expected_old: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        let reference_name = cas_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if let Some(expected_old) = expected_old {
            if reference.target() != Some(expected_old) {
                return Err(stale_reference_error(&reference_name));
            }
        }
        reference
            .delete()
            .map_err(|error| map_reference_cas_error(&reference_name, error))?;
        Ok(())
    }

    pub fn delete_reference_deref(
        &self,
        name: &str,
        expected_old: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        let validated_name = cas_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&validated_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&validated_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let mut direct_reference = reference
            .resolve()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let direct_name = reference_name(&direct_reference)?;
        if let Some(expected_old) = expected_old {
            if direct_reference.target() != Some(expected_old) {
                return Err(stale_reference_error(&direct_name));
            }
        }
        direct_reference
            .delete()
            .map_err(|error| map_reference_cas_error(&direct_name, error))?;
        Ok(())
    }

    pub fn list_commits(
        &self,
        start: Option<Oid>,
        limit: usize,
    ) -> Result<Vec<GitCommit>, GitRepositoryError> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let start = match start {
            Some(start) => start,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_commit_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_commit_head_error)?
            }
        };
        let object = self._repository.find_object(start, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_commit_start_error(start)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(start));
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        revwalk
            .take(limit)
            .map(|result| {
                let oid =
                    result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let commit = self
                    ._repository
                    .find_commit(oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                commit_value(&commit)
            })
            .collect()
    }

    pub fn list_commits_between(
        &self,
        base: Oid,
        tip: Oid,
    ) -> Result<Vec<GitCommit>, GitRepositoryError> {
        self.commit_start(base)?;
        self.commit_start(tip)?;
        if base == tip {
            return Ok(Vec::new());
        }

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .hide(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(tip)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        revwalk
            .map(|result| {
                let oid =
                    result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let commit = self
                    ._repository
                    .find_commit(oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                commit_value(&commit)
            })
            .collect()
    }

    pub fn head_commit(&self) -> Result<Oid, GitRepositoryError> {
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Head(error_details(error))
            }
        })?;
        let head = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(head).map(|_| head)
    }

    pub fn resolve_commitish(&self, name: &str) -> Result<Oid, GitRepositoryError> {
        if name.trim().is_empty() {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "EmptyCommitish".to_owned(),
                message: "commit-ish must not be empty".to_owned(),
            }));
        }
        let object = self
            ._repository
            .revparse_single(name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        match object.kind() {
            Some(git2::ObjectType::Commit) => Ok(object.id()),
            Some(git2::ObjectType::Tag) => object
                .peel(git2::ObjectType::Commit)
                .map(|commit| commit.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error))),
            Some(kind) => Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitish".to_owned(),
                message: format!("commit-ish resolves to {kind:?}, not a commit"),
            })),
            None => Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "UnknownCommitish".to_owned(),
                message: format!("commit-ish object kind is unavailable: {name}"),
            })),
        }
    }

    pub fn commit_parents(&self, commit: Oid) -> Result<Vec<Oid>, GitRepositoryError> {
        let commit = self.commit_start(commit)?;
        Ok(commit.parent_ids().collect())
    }

    pub fn commit_tree_id(&self, commit: Oid) -> Result<Oid, GitRepositoryError> {
        Ok(self.commit_start(commit)?.tree_id())
    }

    pub fn read_head_file_mode<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let head = self.head_commit()?;
        self.read_file_mode_at(head, path)
    }

    pub fn read_file_mode_at<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let Some(entry) = self.tree_path(commit, path)? else {
            return Ok(GitFileMode::Missing);
        };
        git_tree_file_mode(entry.mode)
    }

    pub fn first_commit(&self) -> Result<Option<Oid>, GitRepositoryError> {
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let head = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(head)?;

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut root = None;
        for result in revwalk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if commit.parent_count() == 0 {
                root = Some(oid);
            }
        }

        Ok(root)
    }

    pub fn count_commits(&self, start: Option<Oid>) -> Result<usize, GitRepositoryError> {
        let start = match start {
            Some(start) => start,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_commit_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_commit_head_error)?
            }
        };
        self.commit_start(start)?;

        let mut revwalk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk
            .push(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        revwalk.try_fold(0, |count, oid| {
            oid.map(|_| count + 1)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        })
    }

    pub fn blame<P: AsRef<Path>>(
        &self,
        path: P,
        revision: Option<Oid>,
    ) -> Result<Vec<GitBlameEntry>, GitRepositoryError> {
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let revision = match revision {
            Some(revision) => revision,
            None => self
                ._repository
                .head()
                .map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_blame_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
                .target()
                .ok_or_else(unborn_blame_head_error)?,
        };
        let object = self
            ._repository
            .find_object(revision, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(revision)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(revision));
        }

        let commit = self
            ._repository
            .find_commit(revision)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_blame_path_error(&path_string));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(entry.id()));
        }
        let blob = self
            ._repository
            .find_blob(entry.id())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = git2::BlameOptions::new();
        options.newest_commit(revision);
        let blame = self
            ._repository
            .blame_file(path, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let blame = blame
            .blame_buffer(blob.content())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        for hunk in blame.iter() {
            let commit = self
                ._repository
                .find_commit(hunk.final_commit_id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let author = signature_value(hunk.final_commit_id(), "author", &commit.author())?;
            let summary = commit_summary(&commit)?;
            for line in hunk.final_start_line()..hunk.final_start_line() + hunk.lines_in_hunk() {
                entries.push(GitBlameEntry {
                    line,
                    commit: hunk.final_commit_id(),
                    author: author.clone(),
                    summary: summary.clone(),
                });
            }
        }
        Ok(entries)
    }

    pub fn blame_buffer<P: AsRef<Path>>(
        &self,
        path: P,
        revision: Option<Oid>,
        content: &[u8],
    ) -> Result<Vec<GitBlameEntry>, GitRepositoryError> {
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let revision = match revision {
            Some(revision) => revision,
            None => self
                ._repository
                .head()
                .map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_blame_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
                .target()
                .ok_or_else(unborn_blame_head_error)?,
        };
        let object = self
            ._repository
            .find_object(revision, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(revision)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(revision));
        }

        let commit = self
            ._repository
            .find_commit(revision)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_blame_path_error(&path_string));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if entry.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(entry.id()));
        }
        let mut options = git2::BlameOptions::new();
        options.newest_commit(revision);
        let blame = self
            ._repository
            .blame_file(path, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let blame = blame
            .blame_buffer(content)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        for hunk in blame.iter() {
            let (author, summary) = if hunk.final_commit_id().is_zero() {
                (
                    GitSignature::default(),
                    hunk.summary()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        .unwrap_or_default()
                        .to_owned(),
                )
            } else {
                let commit = self
                    ._repository
                    .find_commit(hunk.final_commit_id())
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                let author_signature = commit.author();
                let author = signature_value(hunk.final_commit_id(), "author", &author_signature)?;
                let summary = commit_summary(&commit)?;
                (author, summary)
            };
            for line in hunk.final_start_line()..hunk.final_start_line() + hunk.lines_in_hunk() {
                entries.push(GitBlameEntry {
                    line,
                    commit: hunk.final_commit_id(),
                    author: author.clone(),
                    summary: summary.clone(),
                });
            }
        }
        Ok(entries)
    }

    pub fn list_tree(&self, commit: Oid) -> Result<Vec<GitTreeEntry>, GitRepositoryError> {
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();
        let mut path_error = None;
        let walk_result = tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    path_error = Some(GitRepositoryError::NonUtf8Path);
                    return git2::TreeWalkResult::Abort;
                }
            };
            entries.push(GitTreeEntry {
                path: format!("{root}{name}"),
                oid: entry.id(),
                mode: entry.filemode(),
                kind: entry.kind(),
            });
            git2::TreeWalkResult::Ok
        });
        if let Some(error) = path_error {
            return Err(error);
        }
        walk_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub fn untracked_paths(
        &self,
        include_ignored: bool,
    ) -> Result<Vec<String>, GitRepositoryError> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .include_ignored(include_ignored)
            .recurse_untracked_dirs(true);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut paths = BTreeSet::new();
        for status_entry in statuses.iter() {
            let status = status_entry.status();
            let is_untracked = status.contains(LibgitStatus::WT_NEW)
                || (include_ignored && status.contains(LibgitStatus::IGNORED));
            if !is_untracked {
                continue;
            }
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            paths.insert(path.to_owned());
        }
        Ok(paths.into_iter().collect())
    }

    pub fn tree_path<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<Option<GitTreeEntry>, GitRepositoryError> {
        let object = self
            ._repository
            .find_object(commit, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_commit_start_error(commit)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(commit));
        }

        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let path = path.as_ref();
        let path_string = path
            .to_str()
            .ok_or(GitRepositoryError::NonUtf8Path)?
            .to_owned();
        let entry = match tree.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        entry.name().map_err(|_| GitRepositoryError::NonUtf8Path)?;
        Ok(Some(GitTreeEntry {
            path: path_string,
            oid: entry.id(),
            mode: entry.filemode(),
            kind: entry.kind(),
        }))
    }

    pub fn lookup_tree_entries_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<GitTreeEntry>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let entry = self.tree_path(commit, &path)?;
                Ok((path, entry))
            })
            .collect()
    }

    pub fn lookup_blob_at<P: AsRef<Path>>(
        &self,
        commit: Oid,
        path: P,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        Ok(self
            .tree_path(commit, path)?
            .and_then(|entry| (entry.kind == Some(git2::ObjectType::Blob)).then_some(entry.oid)))
    }

    pub fn lookup_blobs_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<Oid>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let oid = self.lookup_blob_at(commit, &path)?;
                Ok((path, oid))
            })
            .collect()
    }

    pub fn read_blobs_at_batch(
        &self,
        commit: Oid,
        paths: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Option<Vec<u8>>>, GitRepositoryError> {
        let mut unique_paths = paths.to_vec();
        unique_paths.sort();
        unique_paths.dedup();

        unique_paths
            .into_iter()
            .map(|path| {
                let contents = self
                    .lookup_blob_at(commit, &path)?
                    .map(|oid| self.read_blob(oid))
                    .transpose()?;
                Ok((path, contents))
            })
            .collect()
    }

    pub fn diff_commits(
        &self,
        old: Oid,
        new: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        let old_commit = self.commit_start(old)?;
        let new_commit = self.commit_start(new)?;
        let old_tree = old_commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let new_tree = new_commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let diff = self
            ._repository
            .diff_tree_to_tree(Some(&old_tree), Some(&new_tree), None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = diff
            .deltas()
            .map(|delta| {
                let old_path = diff_path(delta.old_file().path())?;
                let new_path = diff_path(delta.new_file().path())?;
                let (old_path, new_path) = match delta.status() {
                    git2::Delta::Added => (None, new_path),
                    git2::Delta::Deleted => (old_path, None),
                    _ => (old_path, new_path),
                };
                Ok(GitDiffEntry {
                    status: delta.status(),
                    old_path,
                    new_path,
                    old_oid: diff_oid(delta.old_file().id()),
                    new_oid: diff_oid(delta.new_file().id()),
                })
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| {
            left.new_path
                .as_deref()
                .or(left.old_path.as_deref())
                .cmp(&right.new_path.as_deref().or(right.old_path.as_deref()))
                .then_with(|| left.old_path.cmp(&right.old_path))
                .then_with(|| left.new_path.cmp(&right.new_path))
        });
        Ok(entries)
    }

    pub(crate) fn diff_commit_from_first_parent(
        &self,
        commit: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        if let Some(parent) = self.commit_parents(commit)?.into_iter().next() {
            return self.diff_commits(parent, commit);
        }
        Ok(self
            .list_tree(commit)?
            .into_iter()
            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
            .map(|entry| GitDiffEntry {
                status: git2::Delta::Added,
                old_path: None,
                new_path: Some(entry.path),
                old_oid: None,
                new_oid: Some(entry.oid),
            })
            .collect())
    }

    pub fn commit_name_status(&self, oid: Oid) -> Result<Vec<u8>, GitRepositoryError> {
        let commit = self.commit_start(oid)?;
        let new_tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let parent = if commit.parent_count() == 0 {
            None
        } else {
            Some(
                commit
                    .parent(0)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?,
            )
        };
        let old_tree = parent
            .as_ref()
            .map(|parent| parent.tree())
            .transpose()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut diff = self
            ._repository
            .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        diff.find_similar(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut output = Vec::new();
        diff.print(git2::DiffFormat::NameStatus, |_, _, line| {
            output.extend_from_slice(line.content());
            true
        })
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(output)
    }

    pub fn diff_commit_to_worktree(
        &self,
        start: Oid,
    ) -> Result<Vec<GitDiffEntry>, GitRepositoryError> {
        let commit = self.commit_start(start)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = DiffOptions::new();
        options.include_untracked(true).recurse_untracked_dirs(true);
        let diff = self
            ._repository
            .diff_tree_to_workdir_with_index(Some(&tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = diff
            .deltas()
            .map(|delta| {
                let old_path = diff_path(delta.old_file().path())?;
                let new_path = diff_path(delta.new_file().path())?;
                let (old_path, new_path) = match delta.status() {
                    git2::Delta::Added | git2::Delta::Untracked => (None, new_path),
                    git2::Delta::Deleted => (old_path, None),
                    _ => (old_path, new_path),
                };
                Ok(GitDiffEntry {
                    status: delta.status(),
                    old_path,
                    new_path,
                    old_oid: diff_oid(delta.old_file().id()),
                    new_oid: diff_oid(delta.new_file().id()),
                })
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| {
            left.new_path
                .as_deref()
                .or(left.old_path.as_deref())
                .cmp(&right.new_path.as_deref().or(right.old_path.as_deref()))
                .then_with(|| left.old_path.cmp(&right.old_path))
                .then_with(|| left.new_path.cmp(&right.new_path))
        });
        Ok(entries)
    }

    pub fn object_kind(&self, oid: Oid) -> Result<git2::ObjectType, GitRepositoryError> {
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        object.kind().ok_or_else(|| unknown_object_kind_error(oid))
    }

    pub fn object_sizes(&self, oids: &[Oid]) -> Result<BTreeMap<Oid, usize>, GitRepositoryError> {
        let mut unique_oids = oids.to_vec();
        unique_oids.sort_unstable();
        unique_oids.dedup();

        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut sizes = BTreeMap::new();
        for oid in unique_oids {
            let object = match odb.read(oid) {
                Ok(object) => object,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            sizes.insert(oid, object.data().len());
        }
        Ok(sizes)
    }

    pub fn list_objects(
        &self,
        base: Oid,
        head: Oid,
    ) -> Result<Vec<GitObjectEntry>, GitRepositoryError> {
        self.commit_start(base)?;
        self.commit_start(head)?;

        let mut excluded_objects = BTreeMap::new();
        let no_exclusions = BTreeSet::new();
        let mut base_walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        base_walk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        base_walk
            .push(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for result in base_walk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            excluded_objects.entry(oid).or_insert(None);
            let tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            self.collect_tree_objects(&tree, &no_exclusions, &mut excluded_objects)?;
        }
        let excluded_oids = excluded_objects.into_keys().collect::<BTreeSet<_>>();

        let mut objects = BTreeMap::new();
        let mut head_walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        head_walk
            .hide(base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for result in head_walk {
            let oid =
                result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            objects.entry(oid).or_insert(None);
            let tree = commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            self.collect_tree_objects(&tree, &excluded_oids, &mut objects)?;
        }

        Ok(objects
            .into_iter()
            .map(|(oid, path)| GitObjectEntry { oid, path })
            .collect())
    }

    pub fn read_blob(&self, oid: Oid) -> Result<Vec<u8>, GitRepositoryError> {
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(oid));
        }
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(blob.content().to_vec())
    }

    pub fn read_blob_at_head<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let head = self.head_commit()?;
        self.lookup_blob_at(head, path)?
            .map(|oid| self.read_blob(oid))
            .transpose()
    }

    pub fn clean_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let path = path.as_ref();
        self.checkout_form_policy(path)?;
        // The supplied bytes can be a partial submit, not the file currently on disk.
        // The path hint preserves Git's attribute and automatic binary-detection rules.
        let mut writer = self
            ._repository
            .blob_writer(Some(path))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        writer.write_all(bytes).map_err(|error| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: format!("Io({:?})", error.kind()),
                message: format!("could not clean {}: {error}", path.display()),
            })
        })?;
        let oid = writer
            .commit()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        self.read_blob(oid)
    }

    pub fn read_blob_worktree_form<P: AsRef<Path>>(
        &self,
        oid: Oid,
        path: P,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let bytes = self.read_blob(oid)?;
        let policy = self.checkout_form_policy(path)?;
        convert_checkout_form(&bytes, &policy).map_err(GitRepositoryError::CheckoutForm)
    }

    pub(crate) fn checkout_form_reader_at(&self, commit: Oid) -> Result<Self, GitRepositoryError> {
        let reader = Self::discover(&self.info.git_dir)?;
        let tree = reader
            ._repository
            .find_commit(commit)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index = git2::Index::new()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        drop(tree);
        // Base attributes must not come from pending edits. This index is memory-only
        // and belongs to a separate repository handle, not the source handle.
        reader
            ._repository
            .set_index(&mut index)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(reader)
    }

    pub(crate) fn read_blob_index_worktree_form(
        &self,
        oid: Oid,
        path: &Path,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let policy = self.checkout_form_policy_with_flags(path, AttrCheckFlags::INDEX_ONLY)?;
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let text =
            checkout_form_attribute(&self._repository, path, "text", AttrCheckFlags::INDEX_ONLY)?;
        let automatic = match text {
            AttrValue::False => return Ok(blob.content().to_vec()),
            AttrValue::True => false,
            AttrValue::Unspecified => {
                let eol = checkout_form_attribute(
                    &self._repository,
                    path,
                    "eol",
                    AttrCheckFlags::INDEX_ONLY,
                )?;
                if matches!(eol, AttrValue::Unspecified)
                    && !self
                        .local_config_value("core.autocrlf")?
                        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
                {
                    return Ok(blob.content().to_vec());
                }
                matches!(eol, AttrValue::Unspecified)
            }
            AttrValue::String(text) => match text.to_ascii_lowercase().as_str() {
                "false" => return Ok(blob.content().to_vec()),
                "true" => false,
                "auto" => true,
                _ => return Err(malformed_checkout_attribute("text", text)),
            },
            AttrValue::Bytes(text) => {
                return Err(malformed_checkout_attribute_bytes("text", text));
            }
        };
        let policy = if policy == CheckoutFormPolicy::Preserve
            && matches!(
                checkout_form_attribute(
                    &self._repository,
                    path,
                    "eol",
                    AttrCheckFlags::INDEX_ONLY,
                )?,
                AttrValue::Unspecified
            ) {
            if cfg!(windows) {
                CheckoutFormPolicy::Crlf
            } else {
                CheckoutFormPolicy::Lf
            }
        } else {
            policy
        };
        // Git checkout expands LF only for CRLF output. It never cleans stored CRLF.
        // Automatic expansion preserves existing CR and full-buffer binary data.
        if policy != CheckoutFormPolicy::Crlf
            || (automatic && automatic_checkout_preserves(blob.content()))
        {
            return Ok(blob.content().to_vec());
        }
        convert_checkout_form(blob.content(), &policy).map_err(GitRepositoryError::CheckoutForm)
    }

    pub fn read_head_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let path = path.as_ref();
        let Some(bytes) = self.read_blob_at_head(path)? else {
            return Ok(None);
        };
        let policy = self.checkout_form_policy(path)?;
        convert_checkout_form(&bytes, &policy)
            .map(Some)
            .map_err(GitRepositoryError::CheckoutForm)
    }

    pub fn visit_blob_chunks<F>(
        &self,
        oid: Oid,
        chunk_size: usize,
        mut visitor: F,
    ) -> Result<(), GitRepositoryError>
    where
        F: FnMut(&[u8]),
    {
        if chunk_size == 0 {
            return Err(invalid_blob_chunk_size_error());
        }
        let object = self._repository.find_object(oid, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_object_error(oid)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Blob) {
            return Err(non_blob_object_error(oid));
        }
        let blob = self
            ._repository
            .find_blob(oid)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for chunk in blob.content().chunks(chunk_size) {
            visitor(chunk);
        }
        Ok(())
    }

    pub fn read_blobs(
        &self,
        oids: &[Oid],
    ) -> Result<BTreeMap<Oid, Option<Vec<u8>>>, GitRepositoryError> {
        let mut unique_oids = oids.to_vec();
        unique_oids.sort_unstable();
        unique_oids.dedup();

        let mut blobs = BTreeMap::new();
        for oid in unique_oids {
            let contents = match self._repository.find_object(oid, None) {
                Ok(object) if object.kind() == Some(git2::ObjectType::Blob) => Some(
                    self._repository
                        .find_blob(oid)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        .content()
                        .to_vec(),
                ),
                Ok(_) => None,
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            blobs.insert(oid, contents);
        }
        Ok(blobs)
    }

    pub fn update_reference_cas(
        &self,
        name: &str,
        new_target: Oid,
        expected_old: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let reference = match expected_old {
            Some(expected_old) => self
                ._repository
                .reference_matching(
                    &reference_name,
                    new_target,
                    true,
                    expected_old,
                    "compare-and-swap reference update",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
            None => self
                ._repository
                .reference(
                    &reference_name,
                    new_target,
                    false,
                    "create absent reference",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
        };
        reference_value(&reference, reference_name)
    }

    pub fn update_reference(
        &self,
        name: &str,
        new_target: Oid,
    ) -> Result<GitReference, GitRepositoryError> {
        let validated_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let direct_name = match self._repository.find_reference(&validated_name) {
            Ok(reference) => {
                let resolved = reference
                    .resolve()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                reference_name(&resolved)?
            }
            Err(error) if error.code() == ErrorCode::NotFound => validated_name.clone(),
            Err(error) => return Err(GitRepositoryError::Reference(error_details(error))),
        };
        let reference = self
            ._repository
            .reference(
                &direct_name,
                new_target,
                true,
                "replace dereferenced reference",
            )
            .map_err(|error| map_reference_cas_error(&direct_name, error))?;
        reference_value(&reference, direct_name)
    }

    pub fn update_reference_no_deref(
        &self,
        name: &str,
        new_target: Oid,
        expected_old: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = cas_reference_name(name)?;
        let target = self
            ._repository
            .find_object(new_target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_target_error(new_target)
                } else {
                    invalid_reference_target_error(new_target, error.message())
                }
            })?;
        if target.kind() != Some(git2::ObjectType::Commit) {
            return Err(invalid_reference_target_error(
                new_target,
                "object is not a commit",
            ));
        }

        let reference = match expected_old {
            Some(expected_old) => {
                let current =
                    self._repository
                        .find_reference(&reference_name)
                        .map_err(|error| {
                            if error.code() == ErrorCode::NotFound {
                                missing_reference_error(&reference_name)
                            } else {
                                GitRepositoryError::Reference(error_details(error))
                            }
                        })?;
                let current_target = current
                    .resolve()
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                    .target()
                    .ok_or_else(|| {
                        invalid_reference_target_error(
                            expected_old,
                            "reference has no resolved commit target",
                        )
                    })?;
                if current_target != expected_old {
                    return Err(stale_reference_error(&reference_name));
                }
                self._repository
                    .reference_matching(
                        &reference_name,
                        new_target,
                        true,
                        expected_old,
                        "compare-and-swap no-deref reference update",
                    )
                    .map_err(|error| map_reference_cas_error(&reference_name, error))?
            }
            None => self
                ._repository
                .reference(
                    &reference_name,
                    new_target,
                    true,
                    "replace no-deref reference",
                )
                .map_err(|error| map_reference_cas_error(&reference_name, error))?,
        };
        reference_value(&reference, reference_name)
    }

    pub fn create_lightweight_tag(
        &self,
        name: &str,
        target: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_head_error)?
            }
        };

        let reference = self
            ._repository
            .reference(
                &reference_name,
                target,
                false,
                "create lightweight tag reference",
            )
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference_value(&reference, reference_name)
    }

    pub fn create_annotated_tag(
        &self,
        name: &str,
        target: Option<Oid>,
        signature: &TagSignature,
        message: &str,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_head_error)?
            }
        };
        let target = self
            ._repository
            .find_object(target, None)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_tag_target_error(target)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let tagger = Signature::new(
            &signature.name,
            &signature.email,
            &Time::new(signature.timestamp_seconds, signature.offset_minutes),
        )
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let tag_oid = self
            ._repository
            .tag(name, &target, &tagger, message, false)
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if reference.target() != Some(tag_oid) {
            return Err(GitRepositoryError::Reference(GitErrorDetails {
                code: "ReferenceTargetMismatch".to_owned(),
                message: format!("created tag reference has unexpected target: {reference_name}"),
            }));
        }
        reference_value(&reference, reference_name)
    }

    pub fn delete_tag(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = tag_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference
            .delete()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }

    pub fn delete_lightweight_tag(&self, name: &str) -> Result<(), GitRepositoryError> {
        self.delete_tag(name)
    }

    pub fn create_local_branch(
        &self,
        name: &str,
        target: Option<Oid>,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let target = match target {
            Some(target) => target,
            None => {
                let head = self._repository.head().map_err(|error| {
                    if error.code() == ErrorCode::UnbornBranch {
                        unborn_branch_head_error()
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?;
                head.target().ok_or_else(unborn_branch_head_error)?
            }
        };
        self._repository.find_commit(target).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_branch_target_error(target)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;

        let reference = self
            ._repository
            .reference(
                &reference_name,
                target,
                false,
                "create local branch reference",
            )
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    duplicate_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference_value(&reference, reference_name)
    }

    pub fn fast_forward_local_branch(
        &self,
        name: &str,
        target: Oid,
    ) -> Result<GitReference, GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let current = reference.target().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidReferenceTarget".to_owned(),
                message: format!("local branch has no direct commit target: {reference_name}"),
            })
        })?;
        self.commit_start(current)?;
        self.commit_start(target)?;
        if current != target
            && !self
                ._repository
                .graph_descendant_of(target, current)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Err(fast_forward_required_error(
                &reference_name,
                current,
                target,
            ));
        }
        self.update_reference_cas(&reference_name, target, Some(current))
    }

    pub fn delete_local_branch(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let mut reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        reference
            .delete()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }

    pub fn reset_hard(&self, target: Oid) -> Result<(), GitRepositoryError> {
        let commit = self.commit_start(target)?;
        self._repository
            .reset(commit.as_object(), ResetType::Hard, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn rebase_abort(&self) -> Result<(), GitRepositoryError> {
        let mut rebase = self
            ._repository
            .open_rebase(None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        rebase
            .abort()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn rebase_onto(
        &self,
        new_base: Oid,
        old_base: Oid,
        branch: &str,
    ) -> Result<(), GitRepositoryError> {
        self.require_commit_allowed()?;
        self.commit_start(new_base)?;
        self.commit_start(old_base)?;

        let branch_reference = if branch == "HEAD" {
            self._repository
                .find_reference("HEAD")
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?
        } else {
            let reference_name = local_branch_reference_name(branch)?;
            self._repository
                .find_reference(&reference_name)
                .map_err(|error| {
                    if error.code() == ErrorCode::NotFound {
                        missing_reference_error(&reference_name)
                    } else {
                        GitRepositoryError::Reference(error_details(error))
                    }
                })?
        };
        let branch_annotated = self
            ._repository
            .reference_to_annotated_commit(&branch_reference)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let upstream_annotated = self
            ._repository
            .find_annotated_commit(old_base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let onto_annotated = self
            ._repository
            .find_annotated_commit(new_base)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let mut rebase = self
            ._repository
            .rebase(
                Some(&branch_annotated),
                Some(&upstream_annotated),
                Some(&onto_annotated),
                None,
            )
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        while let Some(operation) = rebase.next() {
            let operation =
                operation.map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let commit = self
                ._repository
                .find_commit(operation.id())
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let message = commit_text(commit.id(), "message", commit.message_bytes())?;
            let author = commit.author();
            let committer = commit.committer();
            self.require_commit_allowed()?;
            rebase
                .commit(Some(&author), &committer, Some(&message))
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        rebase
            .finish(None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn merge_ff_only(&self, target: Oid) -> Result<(), GitRepositoryError> {
        let target_commit = self.commit_start(target)?;
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        let current = head.target().ok_or_else(unborn_commit_head_error)?;
        self.commit_start(current)?;

        if current == target {
            return Ok(());
        }
        if !self
            ._repository
            .graph_descendant_of(target, current)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Err(fast_forward_required_error("HEAD", current, target));
        }

        self._repository
            .reset(target_commit.as_object(), ResetType::Hard, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn checkout_detached(&self, target: Oid) -> Result<(), GitRepositoryError> {
        let commit = self.commit_start(target)?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        checkout.update_index(true);
        self._repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .clear()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        self._repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn set_head_detached(&self, target: Oid) -> Result<(), GitRepositoryError> {
        self.commit_start(target)?;
        self._repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))
    }

    pub fn attach_branch(&self, name: &str, expected: Oid) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let mut transaction = self
            ._repository
            .transaction()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        transaction
            .lock_ref("HEAD")
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        transaction
            .lock_ref(&reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if reference.target() != Some(expected) {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "BranchTipMismatch".to_owned(),
                message: format!("local branch {name} does not point to {expected}"),
            }));
        }
        if self.head_commit()? != expected {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "HeadTipMismatch".to_owned(),
                message: format!("HEAD no longer points to {expected}"),
            }));
        }
        transaction
            .set_symbolic_target("HEAD", &reference_name, None, "reattach local branch")
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        transaction
            .commit()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))
    }

    pub fn checkout_path<P: AsRef<Path>>(
        &self,
        target: Oid,
        path: P,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        match tree.get_path(path) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(missing_checkout_path_error(path));
            }
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        }

        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        checkout.update_index(true);
        checkout.path(path);
        self._repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn checkout_branch(&self, name: &str) -> Result<(), GitRepositoryError> {
        let reference_name = local_branch_reference_name(name)?;
        let reference = self
            ._repository
            .find_reference(&reference_name)
            .map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    missing_reference_error(&reference_name)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let target = reference.target().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidReferenceTarget".to_owned(),
                message: format!("local branch has no direct commit target: {reference_name}"),
            })
        })?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        checkout.update_index(true);
        self._repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .clear()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        self._repository
            .set_head(&reference_name)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub(crate) fn unstage_index_paths(
        &self,
        paths: &[String],
    ) -> Result<PathBuf, GitRepositoryError> {
        for path in paths {
            validate_repository_relative_path(Path::new(path))?;
        }
        let git_dir = self._repository.path();
        let backup_path = git_dir.join(format!("index.doctor-{}.backup", uuid::Uuid::new_v4()));
        let publish = write_index_transaction(git_dir, |temporary_index, bytes| {
            let mut backup = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup_path)
                .map_err(|error| index_file_error(&backup_path, error))?;
            backup
                .write_all(bytes)
                .and_then(|()| backup.sync_all())
                .map_err(|error| index_file_error(&backup_path, error))?;
            let mut baseline = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            if let Some(head) = self.info().head.as_deref() {
                let target = Oid::from_str(head)
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                let tree = self
                    .commit_start(target)?
                    .tree()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                baseline
                    .read_tree(&tree)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            let mut index = git2::Index::open(temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for path in paths {
                let path = Path::new(path);
                for stage in 0..=3 {
                    if index.get_path(path, stage).is_some() {
                        index
                            .remove(path, stage)
                            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    }
                }
                if let Some(entry) = baseline.get_path(path, 0) {
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let current = Self::discover(git_dir)?;
            if current.info().head != self.info().head {
                return Err(index_input_error("HEAD changed during index unstaging"));
            }
            Ok(())
        });
        if let Err(error) = publish {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "IndexUnstage".to_owned(),
                message: format!("{error}; original index backup: {}", backup_path.display()),
            }));
        }
        Ok(backup_path)
    }

    pub(crate) fn refresh_phantom_path(
        &self,
        target: Oid,
        path: &Path,
    ) -> Result<(), GitRepositoryError> {
        validate_repository_relative_path(path)?;
        write_index_transaction(self._repository.path(), |temporary_index, _bytes| {
            self.refresh_locked_phantom_index(target, path, temporary_index)
        })?;
        let persisted = Repository::open(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if persisted
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?
            .id()
            != target
        {
            return Err(index_input_error("HEAD changed during phantom repair"));
        }
        if persisted
            .status_file(path)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?
            != LibgitStatus::CURRENT
        {
            return Err(index_input_error(
                "phantom path remains modified after stat refresh",
            ));
        }
        Ok(())
    }

    fn refresh_locked_phantom_index(
        &self,
        target: Oid,
        path: &Path,
        lock_path: &Path,
    ) -> Result<(), GitRepositoryError> {
        // Keep a rejected refresh out of the caller's shared in-memory index.
        let repository = Repository::open(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let head = repository
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        if head.id() != target {
            return Err(index_input_error("HEAD changed before phantom repair"));
        }
        let tree = head
            .tree()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let tree_entry = tree
            .get_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = git2::Index::open(lock_path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        repository
            .set_index(&mut index)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let original = index
            .get_path(path, 0)
            .ok_or_else(|| index_input_error("phantom path has no stage-zero index entry"))?;
        if (1..=3).any(|stage| index.get_path(path, stage).is_some())
            || original.id != tree_entry.id()
            || original.mode != tree_entry.filemode() as u32
        {
            return Err(index_input_error("phantom path index differs from HEAD"));
        }
        index
            .add_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut refreshed = index
            .get_path(path, 0)
            .ok_or_else(|| index_input_error("phantom refresh produced no index entry"))?;
        if refreshed.id != original.id
            || refreshed.mode != original.mode
            || refreshed.path != original.path
        {
            return Err(index_input_error(
                "phantom path changed during stat refresh",
            ));
        }
        refreshed.flags = original.flags;
        refreshed.flags_extended = original.flags_extended;
        index
            .add(&refreshed)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub fn restore_head(
        &self,
        head: &str,
        ref_name: Option<&str>,
    ) -> Result<(), GitRepositoryError> {
        let oid = Oid::from_str(head).map_err(|error| {
            GitRepositoryError::Head(GitErrorDetails {
                code: "InvalidObjectId".to_owned(),
                message: error.message().to_owned(),
            })
        })?;
        let commit = self
            ._repository
            .find_commit(oid)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;

        match ref_name {
            Some(name) if name.starts_with("refs/heads/") && name.len() > "refs/heads/".len() => {
                self._repository
                    .reference(name, oid, true, "restore snapshot HEAD")
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                self._repository
                    .set_head(name)
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            }
            _ => self
                ._repository
                .set_head_detached(oid)
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?,
        }

        self._repository
            .reset(commit.as_object(), ResetType::Hard, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn validate_stream_refs(
        &self,
        streams: &BTreeMap<String, String>,
    ) -> Result<(), GitRepositoryError> {
        for (name, tip) in streams {
            stream_reference_name(name)?;
            let oid = Oid::from_str(tip).map_err(|error| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidObjectId".to_owned(),
                    message: error.message().to_owned(),
                })
            })?;
            self._repository
                .find_commit(oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        Ok(())
    }

    pub fn restore_stream_refs(
        &self,
        current: &BTreeMap<String, String>,
        restored: &BTreeMap<String, String>,
    ) -> Result<usize, GitRepositoryError> {
        self.validate_stream_refs(restored)?;
        let mut changed = 0;

        for name in current.keys() {
            if restored.contains_key(name) {
                continue;
            }
            let reference_name = stream_reference_name(name)?;
            match self._repository.find_reference(&reference_name) {
                Ok(mut reference) => {
                    reference
                        .delete()
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    changed += 1;
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            }
        }

        for (name, tip) in restored {
            let oid = Oid::from_str(tip).map_err(|error| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidObjectId".to_owned(),
                    message: error.message().to_owned(),
                })
            })?;
            let reference_name = stream_reference_name(name)?;
            self._repository
                .reference(&reference_name, oid, true, "restore snapshot stream ref")
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            changed += 1;
        }

        Ok(changed)
    }

    pub fn worktree_status(&self) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        let mut options = StatusOptions::new();
        options
            .include_untracked(true)
            .include_ignored(true)
            .recurse_untracked_dirs(true);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut entries = Vec::new();

        for status_entry in statuses.iter() {
            let status = status_entry.status();
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?
                .to_owned();
            let staged = map_change_kinds(
                status,
                LibgitStatus::INDEX_NEW,
                LibgitStatus::INDEX_MODIFIED,
                LibgitStatus::INDEX_DELETED,
                LibgitStatus::INDEX_RENAMED,
                LibgitStatus::INDEX_TYPECHANGE,
            );
            let worktree = map_change_kinds(
                status,
                LibgitStatus::WT_NEW,
                LibgitStatus::WT_MODIFIED,
                LibgitStatus::WT_DELETED,
                LibgitStatus::WT_RENAMED,
                LibgitStatus::WT_TYPECHANGE,
            );
            let conflicted = status.contains(LibgitStatus::CONFLICTED);
            let ignored = status.contains(LibgitStatus::IGNORED);

            if staged.is_empty() && worktree.is_empty() && !conflicted {
                continue;
            }
            if ignored && staged.is_empty() && worktree.is_empty() && !conflicted {
                continue;
            }
            entries.push(WorktreeEntry {
                path,
                staged,
                worktree,
                conflicted,
                ignored,
            });
        }

        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub(crate) fn staged_index_issues(
        &self,
    ) -> Result<Vec<(String, &'static str)>, GitRepositoryError> {
        let statuses = self
            ._repository
            .statuses(None)
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        let mut issues = Vec::new();
        for entry in statuses.iter() {
            if let Some(issue) = staged_index_issue(entry.status()) {
                let path = std::str::from_utf8(entry.path_bytes())
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                issues.push((path.to_owned(), issue));
            }
        }
        issues.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(issues)
    }

    pub fn read_worktree_bytes<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);

        match std::fs::read(&worktree_path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(worktree_file_error(&worktree_path, error)),
        }
    }

    pub fn read_worktree_file_mode<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<GitFileMode, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);
        let metadata = match std::fs::symlink_metadata(&worktree_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(GitFileMode::Missing);
            }
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            return Ok(GitFileMode::Symlink);
        }
        if file_type.is_dir() {
            return Ok(GitFileMode::Directory);
        }
        if !file_type.is_file() {
            return Err(unsupported_worktree_file_type_error(&worktree_path));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o111 != 0 {
                return Ok(GitFileMode::Executable);
            }
        }
        Ok(GitFileMode::Regular)
    }

    pub(crate) fn existing_worktree_names(&self) -> Result<BTreeSet<String>, GitRepositoryError> {
        let registrations = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut names = BTreeSet::new();
        for name in &registrations {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            // Missing checkouts must not stop orphan-ledger inspection.
            match std::fs::metadata(worktree.path()) {
                Ok(metadata) if metadata.is_dir() => {
                    names.insert(name.to_owned());
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(worktree_path_io_error(worktree.path(), error)),
            }
        }
        Ok(names)
    }

    pub(crate) fn registered_worktree_path(
        &self,
        name: &str,
    ) -> Result<Option<PathBuf>, GitRepositoryError> {
        let registrations = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for registered in &registrations {
            let registered = registered
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            if registered == name {
                let worktree = self
                    ._repository
                    .find_worktree(name)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                return Ok(Some(worktree.path().to_path_buf()));
            }
        }
        Ok(None)
    }

    pub fn list_worktrees(&self) -> Result<Vec<GitWorktreeInfo>, GitRepositoryError> {
        let common_git_dir = self._repository.commondir();
        let main_path = common_git_dir.parent().ok_or_else(|| {
            GitRepositoryError::Reference(GitErrorDetails {
                code: "InvalidWorktreePath".to_owned(),
                message: "repository common git directory has no worktree parent".to_owned(),
            })
        })?;
        let main_path = main_path.to_path_buf();
        let main_repository = Repository::open(&main_path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = vec![read_worktree_info(&main_repository, main_path)?];

        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let path = worktree.path().to_path_buf();
            let repository = Repository::open(&path)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            entries.push(read_worktree_info(&repository, path)?);
        }

        entries.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(entries)
    }

    pub fn worktree_add_detached<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let options = git2::WorktreeAddOptions::new();
        let worktree = self
            ._repository
            .worktree(name, path, Some(&options))
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    existing_worktree_path_error(path)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let linked_repository = Repository::open(path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let commit = linked_repository
            .find_commit(target)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force().update_index(false);
        linked_repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = linked_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        linked_repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        drop(index);
        drop(tree);
        drop(commit);
        drop(linked_repository);
        drop(worktree);
        Ok(())
    }

    pub fn worktree_add_no_checkout<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let options = git2::WorktreeAddOptions::new();
        let worktree = self
            ._repository
            .worktree(name, path, Some(&options))
            .map_err(|error| {
                if error.code() == ErrorCode::Exists {
                    existing_worktree_path_error(path)
                } else {
                    GitRepositoryError::Reference(error_details(error))
                }
            })?;
        let linked_repository = Repository::open(path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index = linked_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .clear()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force().remove_untracked(true).remove_ignored(true);
        linked_repository
            .checkout_index(Some(&mut index), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        linked_repository
            .set_head_detached(target)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        drop(index);
        drop(linked_repository);
        drop(worktree);
        Ok(())
    }

    pub fn worktree_prune(&self) -> Result<(), GitRepositoryError> {
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if worktree
                .is_prunable(None)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                worktree
                    .prune(None)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            }
        }

        Ok(())
    }

    pub fn worktree_remove_force<P: AsRef<Path>>(&self, path: P) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        let canonical_path = match path.canonicalize() {
            Ok(path) => Some(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(GitRepositoryError::Reference(GitErrorDetails {
                    code: format!("Io({:?})", error.kind()),
                    message: format!(
                        "could not resolve worktree path {}: {error}",
                        path.display()
                    ),
                }));
            }
        };
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = self
                ._repository
                .find_worktree(name)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let canonical_worktree_path = match worktree.path().canonicalize() {
                Ok(path) => Some(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(GitErrorDetails {
                        code: format!("Io({:?})", error.kind()),
                        message: format!(
                            "could not resolve linked worktree path {}: {error}",
                            worktree.path().display()
                        ),
                    }));
                }
            };
            if worktree.path() != path
                && canonical_path.as_deref() != canonical_worktree_path.as_deref()
            {
                continue;
            }

            let mut prune_options = git2::WorktreePruneOptions::new();
            prune_options.valid(true).locked(true).working_tree(true);
            worktree
                .prune(Some(&mut prune_options))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            return Ok(());
        }

        Err(missing_worktree_error(path))
    }

    pub fn sparse_checkout_init_cone(&self) -> Result<(), GitRepositoryError> {
        self.set_local_config_value("core.sparseCheckout", "true")?;
        self.set_local_config_value("core.sparseCheckoutCone", "true")?;

        let info_path = self._repository.path().join("info");
        std::fs::create_dir_all(&info_path).map_err(|error| {
            sparse_checkout_file_error(&info_path, "create sparse-checkout directory", error)
        })?;
        let sparse_checkout_path = info_path.join("sparse-checkout");
        std::fs::write(&sparse_checkout_path, sparse_checkout_patterns(&[])).map_err(|error| {
            sparse_checkout_file_error(&sparse_checkout_path, "write sparse-checkout file", error)
        })?;
        Ok(())
    }

    pub fn sparse_checkout_set_cone(&self, paths: &[&str]) -> Result<(), GitRepositoryError> {
        let paths = validate_sparse_checkout_paths(paths)?;
        let head = self._repository.head().map_err(|error| {
            if error.code() == ErrorCode::UnbornBranch {
                unborn_commit_head_error()
            } else {
                GitRepositoryError::Head(error_details(error))
            }
        })?;
        let target = head.target().ok_or_else(unborn_commit_head_error)?;
        let commit = self.commit_start(target)?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let entries = index.iter().collect::<Vec<_>>();

        let mut checkout_index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for entry in &entries {
            if sparse_checkout_entry_selected(&entry.path, &paths) {
                checkout_index
                    .add(entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }

        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        checkout.update_index(false);
        self._repository
            .checkout_index(Some(&mut checkout_index), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;

        for mut entry in entries {
            if sparse_checkout_entry_selected(&entry.path, &paths) {
                entry.flags_extended &= !git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
                entry.flags &= !git2::IndexEntryFlag::EXTENDED.bits();
            } else {
                entry.flags |= git2::IndexEntryFlag::EXTENDED.bits();
                entry.flags_extended |= git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
            }
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

        let sparse_checkout_path = self._repository.path().join("info").join("sparse-checkout");
        std::fs::write(&sparse_checkout_path, sparse_checkout_patterns(&paths)).map_err(
            |error| {
                sparse_checkout_file_error(
                    &sparse_checkout_path,
                    "write sparse-checkout file",
                    error,
                )
            },
        )?;
        Ok(())
    }

    pub fn list_index_entries(&self) -> Result<Vec<GitIndexEntry>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut entries = index
            .iter()
            .map(|entry| {
                let path = std::str::from_utf8(&entry.path)
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)?;
                Ok(GitIndexEntry {
                    path,
                    oid: entry.id,
                    mode: entry.mode as i32,
                    stage: ((entry.flags >> 12) & 0x3) as i32,
                })
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        entries.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.stage.cmp(&right.stage))
        });
        Ok(entries)
    }

    pub fn read_tree(&self, tree: Oid) -> Result<(), GitRepositoryError> {
        let tree = self
            ._repository
            .find_tree(tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn write_tree(&self) -> Result<Oid, GitRepositoryError> {
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write_tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))
    }

    pub fn commit_added_files(
        &self,
        files: &[(PathBuf, Vec<u8>, i32)],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let changes = files
            .iter()
            .map(|(path, contents, mode)| GitCommitFile::Upsert {
                path: path.clone(),
                contents: contents.clone(),
                mode: *mode,
            })
            .collect::<Vec<_>>();
        self.commit_files(&changes, message, author, committer)
    }

    pub fn commit_files(
        &self,
        files: &[GitCommitFile],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let parent = self.head_commit()?;
        let parent_commit = self
            ._repository
            .find_commit(parent)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let parent_tree = parent_commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&parent_tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;

        for file in files {
            match file {
                GitCommitFile::Upsert {
                    path,
                    contents,
                    mode,
                } => {
                    validate_repository_relative_path(path)?;
                    let path_text = path.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
                    let oid = self
                        ._repository
                        .blob(contents)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    let prior_entry = index.get_path(path, 0);
                    let mut entry = prior_entry.unwrap_or(git2::IndexEntry {
                        ctime: git2::IndexTime::new(0, 0),
                        mtime: git2::IndexTime::new(0, 0),
                        dev: 0,
                        ino: 0,
                        mode: 0,
                        uid: 0,
                        gid: 0,
                        file_size: contents.len() as u32,
                        id: oid,
                        flags: 0,
                        flags_extended: 0,
                        path: path_text.as_bytes().to_vec(),
                    });
                    entry.id = oid;
                    entry.mode = *mode as u32;
                    entry.file_size = contents.len() as u32;
                    entry.flags &= !0x3000;
                    entry.path = path_text.as_bytes().to_vec();
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
                GitCommitFile::Delete { path } => {
                    validate_repository_relative_path(path)?;
                    index
                        .remove_path(path)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
        }

        let tree = index
            .write_tree_to(&self._repository)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        self.commit_object(tree, &[parent], message, author, committer)
    }

    pub fn require_commit_allowed(&self) -> Result<(), GitRepositoryError> {
        crate::config::require_commit_allowed(self).map_err(|error| {
            GitRepositoryError::Config(GitErrorDetails {
                code: "CommitPolicy".to_owned(),
                message: error.to_string(),
            })
        })
    }

    pub fn commit_object(
        &self,
        tree: Oid,
        parent_oids: &[Oid],
        message: &str,
        author: &GitSignature,
        committer: &GitSignature,
    ) -> Result<Oid, GitRepositoryError> {
        let tree_object = self
            ._repository
            .find_object(tree, None)
            .map_err(|error| commit_object_lookup_error("tree", tree, error))?;
        if tree_object.kind() != Some(git2::ObjectType::Tree) {
            return Err(invalid_commit_object_error("tree", tree));
        }
        let tree = self
            ._repository
            .find_tree(tree)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let parents = parent_oids
            .iter()
            .map(|parent_oid| {
                let parent_object = self
                    ._repository
                    .find_object(*parent_oid, None)
                    .map_err(|error| commit_object_lookup_error("parent", *parent_oid, error))?;
                if parent_object.kind() != Some(git2::ObjectType::Commit) {
                    return Err(invalid_commit_object_error("parent", *parent_oid));
                }
                self._repository
                    .find_commit(*parent_oid)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))
            })
            .collect::<Result<Vec<_>, GitRepositoryError>>()?;
        let parent_refs = parents.iter().collect::<Vec<_>>();
        let author = commit_signature(author)?;
        let committer = commit_signature(committer)?;

        self.require_commit_allowed()?;
        self._repository
            .commit(None, &author, &committer, message, &tree, &parent_refs)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    pub fn add_cacheinfo<P: AsRef<Path>>(
        &self,
        mode: i32,
        oid: Oid,
        path: P,
    ) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        if mode <= 0 {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "InvalidMode".to_owned(),
                message: "index mode must be positive".to_owned(),
            }));
        }
        let path = path.to_str().ok_or(GitRepositoryError::NonUtf8Path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let prior_entry = index.get_path(Path::new(path), 0);
        let has_entry = (0..=3).any(|stage| index.get_path(Path::new(path), stage).is_some());
        if has_entry {
            index
                .remove_path(Path::new(path))
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let mut entry = prior_entry.unwrap_or(git2::IndexEntry {
            ctime: git2::IndexTime::new(0, 0),
            mtime: git2::IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: oid,
            flags: 0,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        });
        if entry.id != oid {
            // A different blob invalidates the cached worktree size and times.
            entry.ctime = git2::IndexTime::new(0, 0);
            entry.mtime = git2::IndexTime::new(0, 0);
            entry.file_size = 0;
        }
        entry.id = oid;
        entry.mode = mode as u32;
        entry.flags &= !0x3000;
        entry.path = path.as_bytes().to_vec();
        index
            .add(&entry)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn add_worktree_path<P: AsRef<Path>>(
        &self,
        path: P,
        mode: i32,
    ) -> Result<Oid, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let bytes = self.read_worktree_bytes(path)?.ok_or_else(|| {
            GitRepositoryError::Index(GitErrorDetails {
                code: "MissingWorktreeFile".to_owned(),
                message: format!("worktree file is missing: {}", path.display()),
            })
        })?;
        let oid = self
            ._repository
            .blob(&bytes)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        self.add_cacheinfo(mode, oid, path)?;
        Ok(oid)
    }

    pub fn remove_path<P: AsRef<Path>>(&self, path: P) -> Result<(), GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let has_entry = (0..=3).any(|stage| index.get_path(path, stage).is_some());
        if !has_entry {
            return Ok(());
        }
        index
            .remove_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(())
    }

    pub fn stage_path<P: AsRef<Path>>(&self, path: P) -> Result<IndexRollback, GitRepositoryError> {
        let path = path.as_ref();
        validate_repository_relative_path(path)?;
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if (1..=3).any(|stage| index.get_path(path, stage).is_some()) {
            return Err(index_input_error(
                "cannot stage a path with unresolved index conflicts",
            ));
        }
        let prior_entry = index.get_path(path, 0);
        index
            .add_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index.get_path(path, 0).ok_or_else(|| {
            index_input_error("staging succeeded without creating an index entry")
        })?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let expected_entry = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?
            .get_path(path, 0)
            .ok_or_else(|| {
                index_input_error("staging succeeded without creating an index entry")
            })?;
        Ok(IndexRollback {
            path: path.to_path_buf(),
            prior_entry,
            repository_git_dir: self._repository.path().to_path_buf(),
            expected_entry,
        })
    }

    pub fn rollback_stage(&self, rollback: IndexRollback) -> Result<(), GitRepositoryError> {
        if rollback.repository_git_dir != self._repository.path() {
            return Err(rollback_conflict_error(
                "rollback token belongs to a different repository",
            ));
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        let current_entry = index.get_path(&rollback.path, 0);
        if current_entry
            .as_ref()
            .is_none_or(|entry| !same_index_entry(entry, &rollback.expected_entry))
        {
            return Err(rollback_conflict_error(
                "repository index entry changed since staging",
            ));
        }
        index
            .remove_path(&rollback.path)
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        if let Some(entry) = rollback.prior_entry {
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        }
        index
            .write()
            .map_err(|error| GitRepositoryError::Rollback(error_details(error)))?;
        Ok(())
    }

    fn validate_object_format(
        object_format: ObjectFormat,
    ) -> Result<ObjectFormat, GitRepositoryError> {
        match object_format {
            ObjectFormat::Sha1 => Ok(ObjectFormat::Sha1),
            ObjectFormat::Sha256 => Err(GitRepositoryError::UnsupportedObjectFormat {
                format: ObjectFormat::Sha256,
            }),
        }
    }

    fn commit_start(&self, start: Oid) -> Result<git2::Commit<'_>, GitRepositoryError> {
        let object = self._repository.find_object(start, None).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_commit_start_error(start)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(non_commit_start_error(start));
        }
        self._repository
            .find_commit(start)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))
    }

    fn collect_tree_objects(
        &self,
        tree: &git2::Tree<'_>,
        excluded: &BTreeSet<Oid>,
        objects: &mut BTreeMap<Oid, Option<String>>,
    ) -> Result<(), GitRepositoryError> {
        if !excluded.contains(&tree.id()) {
            objects.entry(tree.id()).or_insert(None);
        }

        let mut path_error = None;
        let walk_result = tree.walk(git2::TreeWalkMode::PreOrder, |root, entry| {
            let name = match entry.name() {
                Ok(name) => name,
                Err(_) => {
                    path_error = Some(GitRepositoryError::NonUtf8Path);
                    return git2::TreeWalkResult::Abort;
                }
            };
            if excluded.contains(&entry.id()) {
                return git2::TreeWalkResult::Ok;
            }

            match entry.kind() {
                Some(git2::ObjectType::Blob) => {
                    let path = format!("{root}{name}");
                    if let Some(existing) = objects.get_mut(&entry.id()) {
                        if existing
                            .as_deref()
                            .is_none_or(|current| path.as_str() < current)
                        {
                            *existing = Some(path);
                        }
                    } else {
                        objects.insert(entry.id(), Some(path));
                    }
                }
                _ => {
                    objects.entry(entry.id()).or_insert(None);
                }
            }
            git2::TreeWalkResult::Ok
        });
        if let Some(error) = path_error {
            return Err(error);
        }
        walk_result.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(())
    }
}

fn validate_repository_relative_path(path: &Path) -> Result<(), GitRepositoryError> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.to_string_lossy().contains('\0')
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(index_input_error(
            "path must be a non-empty repository-relative path",
        ));
    }

    Ok(())
}

fn worktree_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Status(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!("could not read worktree file {}: {error}", path.display()),
    })
}

fn unsupported_worktree_file_type_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Status(GitErrorDetails {
        code: "UnsupportedFileType".to_owned(),
        message: format!("unsupported worktree file type: {}", path.display()),
    })
}

fn git_tree_file_mode(mode: i32) -> Result<GitFileMode, GitRepositoryError> {
    match mode {
        0o100644 => Ok(GitFileMode::Regular),
        0o100755 => Ok(GitFileMode::Executable),
        0o120000 => Ok(GitFileMode::Symlink),
        0o040000 => Ok(GitFileMode::Directory),
        mode => Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "UnsupportedFileMode".to_owned(),
            message: format!("unsupported Git tree file mode: {mode:o}"),
        })),
    }
}

fn tree_entry_identity(entry: &GitTreeEntry) -> (Oid, i32) {
    (entry.oid, entry.mode)
}

fn directory_only_path(
    base: Option<&GitTreeEntry>,
    ours: Option<&GitTreeEntry>,
    theirs: Option<&GitTreeEntry>,
) -> bool {
    let mut present = [base, ours, theirs].into_iter().flatten();
    present.next().is_some_and(tree_entry_is_directory) && present.all(tree_entry_is_directory)
}

fn tree_entry_is_directory(entry: &GitTreeEntry) -> bool {
    entry.mode == 0o40000 || entry.kind == Some(git2::ObjectType::Tree)
}

fn merge_index_side(
    repository: &GitRepository,
    entry: Option<&git2::IndexEntry>,
) -> Result<GitMergeSide, GitRepositoryError> {
    let Some(entry) = entry else {
        return Ok(GitMergeSide {
            oid: None,
            mode: None,
            bytes: None,
        });
    };
    Ok(GitMergeSide {
        oid: Some(entry.id),
        mode: Some(entry.mode as i32),
        bytes: Some(repository.read_blob(entry.id)?),
    })
}

fn merge_marker_bytes(ours: Option<&[u8]>, theirs: Option<&[u8]>) -> Vec<u8> {
    let mut marker = b"<<<<<<< current\n".to_vec();
    append_marker_side(&mut marker, ours);
    marker.extend_from_slice(b"=======\n");
    append_marker_side(&mut marker, theirs);
    marker.extend_from_slice(b">>>>>>> incoming\n");
    marker
}

fn append_marker_side(target: &mut Vec<u8>, side: Option<&[u8]>) {
    if let Some(side) = side {
        target.extend_from_slice(side);
        if !side.ends_with(b"\n") {
            target.push(b'\n');
        }
    }
}

fn validate_sparse_checkout_paths<'a>(
    paths: &'a [&'a str],
) -> Result<Vec<&'a str>, GitRepositoryError> {
    if paths.is_empty() {
        return Err(index_input_error("sparse checkout paths must not be empty"));
    }

    let mut selected = BTreeSet::new();
    for path in paths {
        if path.is_empty()
            || *path == "."
            || *path == ".."
            || path.contains('/')
            || path.contains('\\')
            || path.contains('\0')
        {
            return Err(index_input_error(
                "sparse checkout paths must be non-empty top-level directories",
            ));
        }
        selected.insert(*path);
    }
    Ok(selected.into_iter().collect())
}

fn sparse_checkout_patterns(paths: &[&str]) -> String {
    let mut patterns = String::from("/*\n!/*/\n");
    for path in paths {
        patterns.push('/');
        patterns.push_str(path);
        patterns.push_str("/\n");
    }
    patterns
}

fn sparse_checkout_entry_selected(path: &[u8], selected: &[&str]) -> bool {
    let Some(separator) = path.iter().position(|byte| *byte == b'/') else {
        return true;
    };
    selected.iter().any(|directory| {
        let directory = directory.as_bytes();
        path.get(..separator) == Some(directory)
            && path
                .get(separator + 1..)
                .is_some_and(|suffix| !suffix.is_empty())
    })
}

fn sparse_checkout_file_error(
    path: &Path,
    operation: &str,
    error: std::io::Error,
) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!("could not {operation} {}: {error}", path.display()),
    })
}

fn validate_worktree_path(path: &Path) -> Result<&str, GitRepositoryError> {
    if path.as_os_str().is_empty() {
        return Err(invalid_worktree_path_error(path));
    }
    let name = path
        .file_name()
        .ok_or_else(|| invalid_worktree_path_error(path))?
        .to_str()
        .ok_or(GitRepositoryError::NonUtf8Path)?;
    if name.is_empty() || name.contains('\0') {
        return Err(invalid_worktree_path_error(path));
    }
    Ok(name)
}

fn invalid_worktree_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidWorktreePath".to_owned(),
        message: format!("invalid worktree path: {}", path.display()),
    })
}

fn existing_worktree_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "AlreadyExists".to_owned(),
        message: format!("worktree destination already exists: {}", path.display()),
    })
}

fn worktree_path_io_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not inspect worktree path {}: {error}",
            path.display()
        ),
    })
}

fn reference_name(reference: &Reference<'_>) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(reference.name_bytes())
        .map(str::to_owned)
        .map_err(|_| GitRepositoryError::NonUtf8Path)
}

fn read_worktree_info(
    repository: &Repository,
    path: PathBuf,
) -> Result<GitWorktreeInfo, GitRepositoryError> {
    let (head, branch, detached) = match repository.head() {
        Ok(reference) => {
            let detached = repository
                .head_detached()
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let branch = (!detached)
                .then(|| {
                    reference
                        .symbolic_target_bytes()
                        .or_else(|| Some(reference.name_bytes()))
                })
                .flatten()
                .map(|target| std::str::from_utf8(target).map(str::to_owned))
                .transpose()
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            (reference.target(), branch, detached)
        }
        Err(error) if error.code() == ErrorCode::UnbornBranch => {
            let reference = repository
                .find_reference("HEAD")
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            let branch = reference
                .symbolic_target_bytes()
                .map(|target| std::str::from_utf8(target).map(str::to_owned))
                .transpose()
                .map_err(|_| GitRepositoryError::NonUtf8Path)?;
            (None, branch, false)
        }
        Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
    };

    Ok(GitWorktreeInfo {
        path,
        head,
        branch,
        detached,
    })
}

fn reference_value(
    reference: &Reference<'_>,
    name: String,
) -> Result<GitReference, GitRepositoryError> {
    let symbolic_target = reference
        .symbolic_target_bytes()
        .map(|target| std::str::from_utf8(target).map(str::to_owned))
        .transpose()
        .map_err(|_| GitRepositoryError::NonUtf8Path)?;
    Ok(GitReference {
        name,
        target: reference.target(),
        symbolic_target,
    })
}

fn empty_reference_input_error(code: &str, message: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: code.to_owned(),
        message: message.to_owned(),
    })
}

fn missing_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("reference not found: {name}"),
    })
}

fn missing_worktree_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("worktree not found: {}", path.display()),
    })
}

fn duplicate_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "AlreadyExists".to_owned(),
        message: format!("reference already exists: {name}"),
    })
}

fn unborn_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot create a tag without a committed HEAD".to_owned(),
    })
}

fn unborn_branch_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot create a branch without a committed HEAD".to_owned(),
    })
}

fn unborn_commit_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot list commits without a committed HEAD".to_owned(),
    })
}

fn unborn_blame_head_error() -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnbornHead".to_owned(),
        message: "cannot blame a file without a committed HEAD".to_owned(),
    })
}

fn missing_tag_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("tag target object not found: {target}"),
    })
}

fn missing_branch_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("branch target commit not found: {target}"),
    })
}

fn missing_reference_target_error(target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("reference target commit not found: {target}"),
    })
}

fn missing_commit_start_error(start: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("commit start not found: {start}"),
    })
}

fn missing_blame_path_error(path: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("blame path not found: {path}"),
    })
}

fn missing_checkout_path_error(path: &Path) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("checkout path not found: {}", path.display()),
    })
}

fn missing_object_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "NotFound".to_owned(),
        message: format!("object not found: {oid}"),
    })
}

fn unknown_object_kind_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "UnknownObjectKind".to_owned(),
        message: format!("object kind is unavailable: {oid}"),
    })
}

fn non_blob_object_error(oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidBlob".to_owned(),
        message: format!("object is not a blob: {oid}"),
    })
}

fn invalid_blob_chunk_size_error() -> GitRepositoryError {
    GitRepositoryError::InvalidInput(GitErrorDetails {
        code: "InvalidChunkSize".to_owned(),
        message: "blob chunk size must be greater than zero".to_owned(),
    })
}

fn non_commit_start_error(start: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidCommitStart".to_owned(),
        message: format!("commit start is not a commit: {start}"),
    })
}

fn fast_forward_required_error(name: &str, current: Oid, target: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "FastForwardRequired".to_owned(),
        message: format!(
            "local branch cannot move backward or diverge: {name} ({current} -> {target})"
        ),
    })
}

fn diff_path(path: Option<&Path>) -> Result<Option<String>, GitRepositoryError> {
    path.map(|path| {
        path.to_str()
            .map(str::to_owned)
            .ok_or(GitRepositoryError::NonUtf8Path)
    })
    .transpose()
}

fn diff_oid(oid: Oid) -> Option<Oid> {
    (oid != Oid::ZERO_SHA1).then_some(oid)
}

#[cfg(test)]
struct TestHttpsCertificatePin {
    certificate_der: Vec<u8>,
    host: String,
}

#[cfg(test)]
thread_local! {
    static TEST_HTTPS_CERTIFICATE_PIN: RefCell<Option<TestHttpsCertificatePin>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestHttpsCertificatePinGuard {
    previous: Option<TestHttpsCertificatePin>,
}

#[cfg(test)]
impl TestHttpsCertificatePinGuard {
    pub(crate) fn new(host: &str, certificate_der: &[u8]) -> Self {
        let previous = TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
            pin.replace(Some(TestHttpsCertificatePin {
                certificate_der: certificate_der.to_vec(),
                host: host.to_owned(),
            }))
        });
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestHttpsCertificatePinGuard {
    fn drop(&mut self) {
        TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
            pin.replace(self.previous.take());
        });
    }
}

#[cfg(test)]
fn test_https_certificate_pin_is_active() -> bool {
    TEST_HTTPS_CERTIFICATE_PIN.with(|pin| pin.borrow().is_some())
}

fn authentication_callbacks(
    provider: Rc<RefCell<GitCredentialProvider>>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
) -> RemoteCallbacks<'static> {
    let mut callbacks = RemoteCallbacks::new();
    callbacks.credentials(move |url, username, allowed_types| {
        let credential = provider
            .borrow_mut()
            .provide_details(url, username, allowed_types)
            .and_then(|credential| credential.to_libgit_credential_details());
        match credential {
            Ok(credential) => Ok(credential),
            Err(details) => {
                *failure.borrow_mut() = Some(details);
                Err(git2::Error::from_str("remote authentication failed"))
            }
        }
    });
    #[cfg(test)]
    if test_https_certificate_pin_is_active() {
        callbacks.certificate_check(|certificate, host| {
            let matches_pin = TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
                pin.borrow().as_ref().is_some_and(|pin| {
                    pin.host == host
                        && certificate.as_x509().is_some_and(|certificate| {
                            certificate.data() == pin.certificate_der.as_slice()
                        })
                })
            });
            if matches_pin {
                Ok(git2::CertificateCheckStatus::CertificateOk)
            } else {
                Err(git2::Error::from_str("test HTTPS certificate pin mismatch"))
            }
        });
    }
    callbacks
}

fn is_https_remote_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => scheme.eq_ignore_ascii_case("https"),
        None => false,
    }
}

fn git_config_credential_provider(config: git2::Config) -> GitCredentialProvider {
    GitCredentialProvider::new(move |url, username, allowed_types| {
        if !is_https_remote_url(url) {
            return Err(GitAuthenticationError::Provider);
        }

        if allowed_types.contains(git2::CredentialType::USER_PASS_PLAINTEXT) {
            let mut helper = git2::CredentialHelper::new(url);
            helper.config(&config).username(username);
            if let Some((username, password)) = helper.execute() {
                return Ok(GitCredential::UsernamePassword { username, password });
            }
        }

        if allowed_types.contains(git2::CredentialType::DEFAULT) {
            return Ok(GitCredential::Default);
        }

        if allowed_types.contains(git2::CredentialType::USERNAME) {
            if let Some(username) = username {
                return Ok(GitCredential::Username {
                    username: username.to_owned(),
                });
            }
        }

        Err(GitAuthenticationError::Provider)
    })
}

fn map_authentication_result(
    result: Result<(), git2::Error>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
) -> Result<(), GitRepositoryError> {
    match result {
        Ok(()) => Ok(()),
        Err(error) => match failure.borrow_mut().take() {
            Some(details) => Err(GitRepositoryError::Authentication(details)),
            None => Err(GitRepositoryError::Remote(error_details(error))),
        },
    }
}

#[cfg(windows)]
fn map_winhttp_compatibility_result(
    result: Result<(), git2::Error>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
) -> Result<(), GitRepositoryError> {
    match map_authentication_result(result, failure) {
        Err(GitRepositoryError::Remote(details))
            if details
                .message
                .starts_with("failed to parse supported auth schemes:") =>
        {
            Err(GitRepositoryError::Authentication(GitErrorDetails {
                code: "WinHttpAuthentication".to_owned(),
                message: "HTTPS authentication compatibility request was not accepted".to_owned(),
            }))
        }
        result => result,
    }
}

#[cfg(windows)]
fn winhttp_compatibility_header(
    result: &Result<(), git2::Error>,
    remote_url: Option<&str>,
    provider: &Rc<RefCell<GitCredentialProvider>>,
    failure: &Rc<RefCell<Option<GitErrorDetails>>>,
) -> Result<Option<String>, GitRepositoryError> {
    let Err(error) = result else {
        return Ok(None);
    };
    if error.class() != git2::ErrorClass::Os
        || !error
            .message()
            .starts_with("failed to parse supported auth schemes:")
        || failure.borrow().is_some()
    {
        return Ok(None);
    }
    let Some(remote_url) = remote_url.filter(|url| is_https_remote_url(url)) else {
        return Ok(None);
    };
    let authentication_error = |message: &str| {
        GitRepositoryError::Authentication(GitErrorDetails {
            code: "WinHttpAuthentication".to_owned(),
            message: message.to_owned(),
        })
    };
    let url = url::Url::parse(remote_url)
        .map_err(|_| authentication_error("HTTPS authentication requires a valid remote URL"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(authentication_error(
            "HTTPS authentication compatibility requires credentials from a credential provider, not the remote URL",
        ));
    }
    let credential = provider
        .borrow_mut()
        .provide_details(remote_url, None, CredentialType::USER_PASS_PLAINTEXT)
        .map_err(GitRepositoryError::Authentication)?;
    let GitCredential::UsernamePassword { username, password } = credential else {
        return Err(authentication_error(
            "HTTPS authentication compatibility requires username/password credentials",
        ));
    };
    if username.contains(':') {
        return Err(authentication_error(
            "Basic authentication requires a username without a colon",
        ));
    }
    // WinHTTP rejects some enterprise Basic challenges before calling the provider.
    // This header must remain operation-scoped and must never follow a redirect.
    let encoded = crate::conflicts::encode_base64(format!("{username}:{password}").as_bytes());
    Ok(Some(format!("Authorization: Basic {encoded}")))
}

fn fetch_remote_with_provider(
    remote: &mut git2::Remote<'_>,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
) -> Result<(), GitRepositoryError> {
    let Some(provider) = provider else {
        return remote
            .fetch(refspecs, None, None)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)));
    };

    let failure = Rc::new(RefCell::new(None));
    let provider = Rc::new(RefCell::new(provider));
    let callbacks = authentication_callbacks(Rc::clone(&provider), Rc::clone(&failure));
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks);
    let result = remote.fetch(refspecs, Some(&mut options), None);
    #[cfg(windows)]
    if let Some(header) = winhttp_compatibility_header(
        &result,
        remote
            .url()
            .map(Some)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?,
        &provider,
        &failure,
    )? {
        remote
            .disconnect()
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        options
            .custom_headers(&[header.as_str()])
            .follow_redirects(git2::RemoteRedirect::None);
        return map_winhttp_compatibility_result(
            remote.fetch(refspecs, Some(&mut options), None),
            failure,
        );
    }
    map_authentication_result(result, failure)
}

fn push_remote_with_provider(
    remote: &mut git2::Remote<'_>,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
) -> Result<(), GitRepositoryError> {
    let Some(provider) = provider else {
        return remote
            .push(refspecs, None)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)));
    };

    let failure = Rc::new(RefCell::new(None));
    let provider = Rc::new(RefCell::new(provider));
    let callbacks = authentication_callbacks(Rc::clone(&provider), Rc::clone(&failure));
    let mut options = PushOptions::new();
    options.remote_callbacks(callbacks);
    let result = remote.push(refspecs, Some(&mut options));
    #[cfg(windows)]
    if let Some(header) = winhttp_compatibility_header(
        &result,
        remote
            .pushurl()
            .and_then(|push_url| match push_url {
                Some(url) => Ok(Some(url)),
                None => remote.url().map(Some),
            })
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?,
        &provider,
        &failure,
    )? {
        remote
            .disconnect()
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        options
            .custom_headers(&[header.as_str()])
            .follow_redirects(git2::RemoteRedirect::None);
        return map_winhttp_compatibility_result(
            remote.push(refspecs, Some(&mut options)),
            failure,
        );
    }
    map_authentication_result(result, failure)
}

fn invalid_reference_target_error(target: Oid, detail: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidReferenceTarget".to_owned(),
        message: format!("reference target is not a commit: {target} ({detail})"),
    })
}

fn cas_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() || !Reference::is_valid_name(name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidReferenceName".to_owned(),
            message: format!("invalid Git reference name: {name}"),
        }));
    }
    Ok(name.to_owned())
}

fn map_reference_cas_error(name: &str, error: git2::Error) -> GitRepositoryError {
    let details = match error.code() {
        ErrorCode::Exists => GitErrorDetails {
            code: "AlreadyExists".to_owned(),
            message: format!("reference already exists: {name}"),
        },
        ErrorCode::Modified => return stale_reference_error(name),
        ErrorCode::NotFound => GitErrorDetails {
            code: "NotFound".to_owned(),
            message: format!("reference not found: {name}"),
        },
        _ => return GitRepositoryError::Reference(error_details(error)),
    };
    GitRepositoryError::Reference(details)
}

fn stale_reference_error(name: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "StaleReference".to_owned(),
        message: format!("reference target no longer matches the expected target: {name}"),
    })
}

fn tag_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidTagName".to_owned(),
            message: "tag name must not be empty".to_owned(),
        }));
    }
    let reference_name = format!("refs/tags/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidTagName".to_owned(),
            message: format!("tag name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

fn local_branch_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidBranchName".to_owned(),
            message: "branch name must not be empty".to_owned(),
        }));
    }
    let reference_name = format!("refs/heads/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidBranchName".to_owned(),
            message: format!("branch name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

fn stream_reference_name(name: &str) -> Result<String, GitRepositoryError> {
    if name.is_empty() || name == "default" {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidStreamName".to_owned(),
            message: "named stream must be non-empty and not default".to_owned(),
        }));
    }
    let reference_name = format!("refs/sd/streams/{name}");
    if !Reference::is_valid_name(&reference_name) {
        return Err(GitRepositoryError::Reference(GitErrorDetails {
            code: "InvalidStreamName".to_owned(),
            message: format!("stream name produces an invalid Git reference: {name}"),
        }));
    }
    Ok(reference_name)
}

fn index_input_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: "InvalidPath".to_owned(),
        message: message.to_owned(),
    })
}

fn index_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Index(GitErrorDetails {
        code: if error.kind() == std::io::ErrorKind::AlreadyExists {
            "Locked".to_owned()
        } else {
            format!("{:?}", error.kind())
        },
        message: format!("{}: {error}", path.display()),
    })
}

fn write_index_transaction(
    git_dir: &Path,
    edit: impl FnOnce(&Path, &[u8]) -> Result<(), GitRepositoryError>,
) -> Result<(), GitRepositoryError> {
    let index_path = git_dir.join("index");
    let lock_path = git_dir.join("index.lock");
    let mut lock = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|error| index_file_error(&lock_path, error))?;
    let temporary_dir = git_dir.join(format!("index.doctor-{}.tmp", uuid::Uuid::new_v4()));
    let temporary_index = temporary_dir.join("index");
    let mut owns_temporary_dir = false;
    // libgit2 replaces the index it writes. Keep that replacement inside our
    // private directory, not on Git's lock pathname, which excludes other writers.
    let write = (|| {
        let bytes =
            std::fs::read(&index_path).map_err(|error| index_file_error(&index_path, error))?;
        std::fs::create_dir(&temporary_dir)
            .map_err(|error| index_file_error(&temporary_dir, error))?;
        owns_temporary_dir = true;
        std::fs::write(&temporary_index, &bytes)
            .map_err(|error| index_file_error(&temporary_index, error))?;
        edit(&temporary_index, &bytes)?;
        let mut completed = std::fs::File::open(&temporary_index)
            .map_err(|error| index_file_error(&temporary_index, error))?;
        std::io::copy(&mut completed, &mut lock)
            .and_then(|_| lock.sync_all())
            .map_err(|error| index_file_error(&lock_path, error))
    })();
    drop(lock);
    let mut cleanup_errors = Vec::new();
    if owns_temporary_dir {
        for path in [temporary_dir.join("index.lock"), temporary_index] {
            if let Err(error) = std::fs::remove_file(&path) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    cleanup_errors.push(format!("{}: {error}", path.display()));
                }
            }
        }
        if let Err(error) = std::fs::remove_dir(&temporary_dir) {
            cleanup_errors.push(format!("{}: {error}", temporary_dir.display()));
        }
    }
    let publish = write.and_then(|()| {
        if !cleanup_errors.is_empty() {
            return Err(index_input_error("temporary index cleanup failed"));
        }
        std::fs::rename(&lock_path, &index_path)
            .map_err(|error| index_file_error(&index_path, error))
    });
    if let Err(error) = publish {
        if let Err(cleanup) = std::fs::remove_file(&lock_path) {
            cleanup_errors.push(format!("{}: {cleanup}", lock_path.display()));
        }
        if !cleanup_errors.is_empty() {
            return Err(GitRepositoryError::Index(GitErrorDetails {
                code: "IndexWriteCleanup".to_owned(),
                message: format!("{error}; cleanup failed: {}", cleanup_errors.join(", ")),
            }));
        }
        return Err(error);
    }
    Ok(())
}

fn rollback_conflict_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Rollback(GitErrorDetails {
        code: "RollbackConflict".to_owned(),
        message: message.to_owned(),
    })
}

fn same_index_entry(left: &git2::IndexEntry, right: &git2::IndexEntry) -> bool {
    left.ctime == right.ctime
        && left.mtime == right.mtime
        && left.dev == right.dev
        && left.ino == right.ino
        && left.mode == right.mode
        && left.uid == right.uid
        && left.gid == right.gid
        && left.file_size == right.file_size
        && left.id == right.id
        && left.flags == right.flags
        && left.flags_extended == right.flags_extended
}

fn map_change_kinds(
    status: LibgitStatus,
    new: LibgitStatus,
    modified: LibgitStatus,
    deleted: LibgitStatus,
    renamed: LibgitStatus,
    type_changed: LibgitStatus,
) -> Vec<ChangeKind> {
    let mut changes = Vec::new();
    if status.contains(new) {
        changes.push(ChangeKind::New);
    }
    if status.contains(modified) {
        changes.push(ChangeKind::Modified);
    }
    if status.contains(deleted) {
        changes.push(ChangeKind::Deleted);
    }
    if status.contains(renamed) {
        changes.push(ChangeKind::Renamed);
    }
    if status.contains(type_changed) {
        changes.push(ChangeKind::TypeChanged);
    }
    changes
}

fn commit_value(commit: &git2::Commit<'_>) -> Result<GitCommit, GitRepositoryError> {
    Ok(GitCommit {
        oid: commit.id(),
        parent_oids: commit.parent_ids().collect(),
        message: commit_text(commit.id(), "message", commit.message_bytes())?,
        summary: commit_summary(commit)?,
        author: signature_value(commit.id(), "author", &commit.author())?,
        committer: signature_value(commit.id(), "committer", &commit.committer())?,
    })
}

fn commit_summary(commit: &git2::Commit<'_>) -> Result<String, GitRepositoryError> {
    match commit.summary_bytes() {
        Some(summary) => commit_text(commit.id(), "summary", summary),
        None => Ok(String::new()),
    }
}

fn commit_text(oid: Oid, field: &str, value: &[u8]) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(value)
        .map(str::to_owned)
        .map_err(|_| invalid_commit_metadata_error(oid, field))
}

fn signature_value(
    oid: Oid,
    field: &str,
    signature: &Signature<'_>,
) -> Result<GitSignature, GitRepositoryError> {
    Ok(GitSignature {
        name: commit_text(oid, &format!("{field} name"), signature.name_bytes())?,
        email: commit_text(oid, &format!("{field} email"), signature.email_bytes())?,
        timestamp_seconds: signature.when().seconds(),
        offset_minutes: signature.when().offset_minutes(),
    })
}

fn commit_signature(signature: &GitSignature) -> Result<Signature<'static>, GitRepositoryError> {
    Signature::new(
        &signature.name,
        &signature.email,
        &Time::new(signature.timestamp_seconds, signature.offset_minutes),
    )
    .map_err(|error| GitRepositoryError::Reference(error_details(error)))
}

fn commit_object_lookup_error(
    object_name: &str,
    oid: Oid,
    error: git2::Error,
) -> GitRepositoryError {
    if error.code() == ErrorCode::NotFound {
        GitRepositoryError::Reference(GitErrorDetails {
            code: "NotFound".to_owned(),
            message: format!("commit {object_name} object not found: {oid}"),
        })
    } else {
        GitRepositoryError::Reference(error_details(error))
    }
}

fn invalid_commit_object_error(object_name: &str, oid: Oid) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: format!(
            "InvalidCommit{}",
            object_name[..1].to_uppercase() + &object_name[1..]
        ),
        message: format!("commit {object_name} object is not valid: {oid}"),
    })
}

fn invalid_commit_metadata_error(oid: Oid, field: &str) -> GitRepositoryError {
    GitRepositoryError::Reference(GitErrorDetails {
        code: "InvalidCommitMetadata".to_owned(),
        message: format!("commit {oid} has invalid UTF-8 in {field}"),
    })
}

fn remote_metadata_text(
    value: &[u8],
    field: &str,
    remote_name: &str,
) -> Result<String, GitRepositoryError> {
    std::str::from_utf8(value).map(str::to_owned).map_err(|_| {
        non_utf8_remote_metadata_error(
            field,
            &format!("remote {remote_name} has invalid UTF-8 in {field}"),
        )
    })
}

fn non_utf8_remote_metadata_error(field: &str, message: &str) -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "NonUtf8RemoteMetadata".to_owned(),
        message: format!("{message} ({field})"),
    })
}

fn empty_remote_name_error() -> GitRepositoryError {
    GitRepositoryError::Remote(GitErrorDetails {
        code: "EmptyRemoteName".to_owned(),
        message: "remote name must not be empty".to_owned(),
    })
}

fn invalid_config_entry_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::Config(GitErrorDetails {
        code: "InvalidConfigEntry".to_owned(),
        message: message.to_owned(),
    })
}

fn validate_checkout_form_path(path: &Path) -> Result<(), GitRepositoryError> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
            code: "InvalidCheckoutFormPath".to_owned(),
            message: "checkout form path must be repository-relative".to_owned(),
        }));
    }
    Ok(())
}

fn automatic_checkout_preserves(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_suffix(b"\x1a").unwrap_or(bytes);
    if bytes.iter().any(|byte| matches!(byte, b'\0' | b'\r')) {
        return true;
    }
    let (printable, nonprintable) =
        bytes
            .iter()
            .fold((0usize, 0usize), |counts, byte| match byte {
                b'\n' => counts,
                b'\t' | b'\x0c' | b'\x0b' | b'\x08' | b'\x1b' => (counts.0 + 1, counts.1),
                _ if byte.is_ascii_control() => (counts.0, counts.1 + 1),
                _ => (counts.0 + 1, counts.1),
            });
    // This is libgit2's full-buffer CRLF-filter classification, not a file-size cap.
    // Its 1:128 boundary is checked against native checkout in the sidequest guards.
    nonprintable > printable / 128
}

fn checkout_form_attribute<'repo>(
    repository: &'repo Repository,
    path: &Path,
    name: &str,
    flags: AttrCheckFlags,
) -> Result<AttrValue<'repo>, GitRepositoryError> {
    let value = repository
        .get_attr_bytes(path, name, flags)
        .map_err(|error| GitRepositoryError::Attributes(error_details(error)))?;
    Ok(AttrValue::from_bytes(value))
}

fn malformed_checkout_attribute(attribute: &str, value: &str) -> GitRepositoryError {
    GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedAttribute {
        attribute: attribute.to_owned(),
        value: value.to_owned(),
    })
}

fn malformed_checkout_attribute_bytes(attribute: &str, value: &[u8]) -> GitRepositoryError {
    malformed_checkout_attribute(attribute, &String::from_utf8_lossy(value))
}

fn malformed_checkout_config(key: &str, value: &str) -> GitRepositoryError {
    GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig {
        key: key.to_owned(),
        value: value.to_owned(),
    })
}

fn config_file_error(path: &Path, error: std::io::Error) -> GitRepositoryError {
    GitRepositoryError::Config(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not read repository config {}: {error}",
            path.display()
        ),
    })
}

fn error_details(error: git2::Error) -> GitErrorDetails {
    GitErrorDetails {
        code: format!("{:?}", error.code()),
        message: error.message().to_owned(),
    }
}

fn map_repository_state(state: LibgitRepositoryState) -> RepositoryState {
    match state {
        LibgitRepositoryState::Clean => RepositoryState::Clean,
        LibgitRepositoryState::Merge => RepositoryState::Merge,
        LibgitRepositoryState::Revert => RepositoryState::Revert,
        LibgitRepositoryState::RevertSequence => RepositoryState::RevertSequence,
        LibgitRepositoryState::CherryPick => RepositoryState::CherryPick,
        LibgitRepositoryState::CherryPickSequence => RepositoryState::CherryPickSequence,
        LibgitRepositoryState::Bisect => RepositoryState::Bisect,
        LibgitRepositoryState::Rebase => RepositoryState::Rebase,
        LibgitRepositoryState::RebaseInteractive => RepositoryState::RebaseInteractive,
        LibgitRepositoryState::RebaseMerge => RepositoryState::RebaseMerge,
        LibgitRepositoryState::ApplyMailbox => RepositoryState::ApplyMailbox,
        LibgitRepositoryState::ApplyMailboxOrRebase => RepositoryState::ApplyMailboxOrRebase,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        reference_name, ChangeKind, GitAuthenticationError, GitConfigEntry, GitCredential,
        GitCredentialProvider, GitFileMode, GitIndexEntry, GitRemote, GitRepository,
        GitRepositoryError, GitSignature, GitTreeEntry, GitWorktreeInfo, ObjectFormat,
        RepositoryInfo, RepositoryState, TagSignature, WorktreeEntry,
    };
    use crate::checkout_form::{CheckoutFormError, CheckoutFormPolicy};
    use crate::test_support::{Required, RequiredErr};
    use git2::{
        build::CheckoutBuilder, IndexEntryExtendedFlag, IndexEntryFlag, Oid, Repository, Signature,
        StatusOptions,
    };
    use sha2::{Digest, Sha256};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("system clock is before Unix epoch")
                .as_nanos();
            let path = std::env::temp_dir()
                .join("git-engine-tests")
                .join(format!("{name}-{unique}"));
            fs::create_dir_all(&path).required("create test repository directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).required("remove test repository");
        }
    }

    fn commit(repository: &Repository) {
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let tree = repository.treebuilder(None).required("create tree builder");
        let tree_id = tree.write().required("write empty tree");
        let tree = repository.find_tree(tree_id).required("find test tree");
        repository
            .commit(Some("HEAD"), &signature, &signature, "test", &tree, &[])
            .required("create test commit");
    }

    fn commit_file(repository: &Repository, path: &str, contents: &str) {
        fs::write(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join(path),
            contents,
        )
        .required("write tracked test file");
        let mut index = repository.index().required("read test index");
        index
            .add_path(Path::new(path))
            .required("stage tracked test file");
        let tree_id = index.write_tree().required("write test tree");
        index.write().required("write tracked test index");
        let tree = repository.find_tree(tree_id).required("find test tree");
        let parent = repository
            .head()
            .required("read test HEAD")
            .peel_to_commit()
            .required("find test parent commit");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "test",
                &tree,
                &[&parent],
            )
            .required("create test commit");
    }

    fn committed_test_repository(name: &str) -> (TestRepository, Repository) {
        let test_repository = TestRepository::new(name);
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        commit(&repository);
        (test_repository, repository)
    }

    fn bare_commit(repository: &Repository, branch: &str) -> Oid {
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create bare test signature");
        let tree = repository
            .treebuilder(None)
            .required("create bare test tree builder");
        let tree_id = tree.write().required("write bare test tree");
        let tree = repository
            .find_tree(tree_id)
            .required("find bare test tree");
        repository
            .commit(
                Some(&format!("refs/heads/{branch}")),
                &signature,
                &signature,
                "test",
                &tree,
                &[],
            )
            .required("create bare test commit")
    }

    fn sparse_test_repository(name: &str) -> (TestRepository, Repository) {
        let (test_repository, repository) = committed_test_repository(name);
        let src_blob = repository
            .blob(b"fn main() {}\n")
            .required("create sparse src blob");
        let mut src_tree_builder = repository
            .treebuilder(None)
            .required("create populated sparse src tree builder");
        src_tree_builder
            .insert("main.rs", src_blob, 0o100644)
            .required("add sparse src file");
        let src_tree_id = src_tree_builder
            .write()
            .required("write populated sparse src tree");
        drop(src_tree_builder);

        let docs_blob = repository
            .blob(b"documentation\n")
            .required("create sparse docs blob");
        let mut docs_tree_builder = repository
            .treebuilder(None)
            .required("create sparse docs tree builder");
        docs_tree_builder
            .insert("readme.md", docs_blob, 0o100644)
            .required("add sparse docs file");
        let docs_tree_id = docs_tree_builder.write().required("write sparse docs tree");
        drop(docs_tree_builder);

        let root_blob = repository
            .blob(b"root\n")
            .required("create sparse root blob");
        let mut root_tree_builder = repository
            .treebuilder(None)
            .required("create sparse root tree builder");
        root_tree_builder
            .insert("README.md", root_blob, 0o100644)
            .required("add sparse root file");
        root_tree_builder
            .insert("src", src_tree_id, 0o040000)
            .required("add sparse src tree");
        root_tree_builder
            .insert("docs", docs_tree_id, 0o040000)
            .required("add sparse docs tree");
        let root_tree_id = root_tree_builder.write().required("write sparse root tree");
        drop(root_tree_builder);
        let root_tree = repository
            .find_tree(root_tree_id)
            .required("find sparse root tree");
        let parent = repository
            .head()
            .required("read sparse fixture parent")
            .peel_to_commit()
            .required("find sparse fixture parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create sparse fixture signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "sparse fixture",
                &root_tree,
                &[&parent],
            )
            .required("create sparse fixture commit");
        drop(root_tree);
        drop(parent);
        (test_repository, repository)
    }

    fn child_commit(repository: &Repository, parent: Oid, contents: &str) -> Oid {
        let blob = repository
            .blob(contents.as_bytes())
            .required("create child commit blob");
        let mut tree_builder = repository
            .treebuilder(None)
            .required("create child commit tree builder");
        tree_builder
            .insert("tracked.txt", blob, 0o100644)
            .required("add child commit tree entry");
        let tree_id = tree_builder.write().required("write child commit tree");
        drop(tree_builder);
        let tree = repository
            .find_tree(tree_id)
            .required("find child commit tree");
        let parent = repository
            .find_commit(parent)
            .required("find child commit parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create child commit signature");
        repository
            .commit(None, &signature, &signature, "child", &tree, &[&parent])
            .required("create child commit")
    }

    #[derive(Debug, Eq, PartialEq)]
    struct RepositorySnapshot {
        references: Vec<(String, Option<Oid>, Option<String>)>,
        head_target: Option<Oid>,
        head_name: Option<String>,
        worktree_status: Vec<(String, u32)>,
        index_entries: Vec<GitIndexEntry>,
        object_format_config: Option<String>,
    }

    fn repository_snapshot(repository: &Repository) -> RepositorySnapshot {
        let references = repository
            .references()
            .required("list repository references");
        let mut references = references
            .map(|reference| {
                let reference = reference.required("read repository reference");
                let name = reference
                    .name()
                    .required("repository reference has a name")
                    .to_owned();
                let symbolic_target = reference
                    .symbolic_target()
                    .required("read repository symbolic target")
                    .map(str::to_owned);
                (name, reference.target(), symbolic_target)
            })
            .collect::<Vec<_>>();
        references.sort_by(|left, right| left.0.cmp(&right.0));

        let head = repository.head().required("read repository HEAD");
        let head_target = head.target();
        let head_name = Some(
            head.name()
                .required("repository HEAD has a name")
                .to_owned(),
        );

        let mut status_options = StatusOptions::new();
        status_options
            .include_untracked(true)
            .include_ignored(true)
            .recurse_untracked_dirs(true);
        let statuses = repository
            .statuses(Some(&mut status_options))
            .required("read repository worktree status");
        let mut worktree_status = statuses
            .iter()
            .map(|entry| {
                (
                    std::str::from_utf8(entry.path_bytes())
                        .required("worktree status path is UTF-8")
                        .to_owned(),
                    entry.status().bits(),
                )
            })
            .collect::<Vec<_>>();
        worktree_status.sort_by(|left, right| left.0.cmp(&right.0));

        let index = repository.index().required("read repository index");
        let mut index_entries = index
            .iter()
            .map(|entry| GitIndexEntry {
                path: std::str::from_utf8(&entry.path)
                    .required("index path is UTF-8")
                    .to_owned(),
                oid: entry.id,
                mode: entry.mode as i32,
                stage: ((entry.flags >> 12) & 0x3) as i32,
            })
            .collect::<Vec<_>>();
        index_entries.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.stage.cmp(&right.stage))
        });

        let config_path = repository.commondir().join("config");
        let config = git2::Config::open(&config_path).required("open local repository config");
        let object_format_config = config
            .get_string("extensions.objectFormat")
            .map(Some)
            .or_else(|error| {
                if error.code() == git2::ErrorCode::NotFound {
                    Ok(None)
                } else {
                    Err(error)
                }
            })
            .required("read local object format config");

        RepositorySnapshot {
            references,
            head_target,
            head_name,
            worktree_status,
            index_entries,
            object_format_config,
        }
    }

    #[test]
    fn local_config_write_sets_values_including_an_explicit_empty_value() {
        let (test_repository, repository) = committed_test_repository("local-config-write-set");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .set_local_config_value("soda.write.value", "configured")
            .required("set local config value");
        discovered
            .set_local_config_value("soda.write.empty", "")
            .required("set explicit empty local config value");

        assert_eq!(
            discovered
                .local_config_value("soda.write.value")
                .required("read set local config value"),
            Some("configured".to_owned())
        );
        assert_eq!(
            discovered
                .local_config_value("soda.write.empty")
                .required("read explicit empty local config value"),
            Some(String::new())
        );
        assert_eq!(
            discovered
                .config_value("soda.write.value")
                .required("read effective config value"),
            Some("configured".to_owned())
        );
        drop(repository);
    }

    #[test]
    fn local_config_write_unsets_existing_and_absent_values_idempotently() {
        let (test_repository, repository) = committed_test_repository("local-config-write-unset");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .set_local_config_value("soda.write.value", "configured")
            .required("set local config value to unset");

        discovered
            .unset_local_config_value("soda.write.value")
            .required("unset existing local config value");
        discovered
            .unset_local_config_value("soda.write.value")
            .required("unset absent local config value");

        assert_eq!(
            discovered
                .local_config_value("soda.write.value")
                .required("read unset local config value"),
            None
        );
        drop(repository);
    }

    #[test]
    fn local_config_write_rejects_malformed_missing_and_non_file_config() {
        let (test_repository, repository) = committed_test_repository("local-config-write-errors");
        let config_path = repository.path().join("config");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        fs::write(&config_path, "[malformed").required("write malformed local config");
        let malformed = discovered
            .set_local_config_value("soda.write.value", "configured")
            .required_err("malformed local config must fail");
        assert!(matches!(malformed, GitRepositoryError::Config(_)));

        fs::remove_file(&config_path).required("remove local config");
        let missing = discovered
            .unset_local_config_value("soda.write.value")
            .required_err("missing local config must fail");
        assert!(matches!(missing, GitRepositoryError::Config(_)));

        fs::create_dir(&config_path).required("create non-file local config path");
        let non_file = discovered
            .set_local_config_value("soda.write.value", "configured")
            .required_err("non-file local config must fail");
        assert!(matches!(
            non_file,
            GitRepositoryError::Config(details)
                if details.code == "InvalidConfigEntry"
        ));
        drop(repository);
    }

    #[test]
    fn checkout_policy_resolves_path_attributes() {
        let (test_repository, repository) = committed_test_repository("checkout-policy-attributes");
        commit_file(
            &repository,
            ".gitattributes",
            "lf.txt eol=lf\ncrlf.txt eol=crlf\nraw.txt text=false\n",
        );
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .checkout_form_policy(Path::new("lf.txt"))
                .required("resolve lf checkout policy"),
            CheckoutFormPolicy::Lf
        );
        assert_eq!(
            discovered
                .checkout_form_policy(Path::new("crlf.txt"))
                .required("resolve crlf checkout policy"),
            CheckoutFormPolicy::Crlf
        );
        assert_eq!(
            discovered
                .checkout_form_policy(Path::new("raw.txt"))
                .required("resolve raw checkout policy"),
            CheckoutFormPolicy::Preserve
        );
        drop(repository);
    }

    #[test]
    fn checkout_policy_resolves_local_config_modes() {
        let (test_repository, repository) = committed_test_repository("checkout-policy-config");
        commit_file(&repository, "file.txt", "content\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let path = Path::new("file.txt");

        discovered
            .set_local_config_value("core.autocrlf", "true")
            .required("set autocrlf true");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve autocrlf true checkout policy"),
            CheckoutFormPolicy::Crlf
        );

        discovered
            .set_local_config_value("core.autocrlf", "input")
            .required("set autocrlf input");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve autocrlf input checkout policy"),
            CheckoutFormPolicy::Lf
        );

        discovered
            .set_local_config_value("core.autocrlf", "false")
            .required("set autocrlf false");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve autocrlf false checkout policy"),
            CheckoutFormPolicy::Preserve
        );

        discovered
            .set_local_config_value("core.eol", "lf")
            .required("set core eol lf");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve core eol lf checkout policy"),
            CheckoutFormPolicy::Lf
        );

        discovered
            .set_local_config_value("core.eol", "crlf")
            .required("set core eol crlf");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve core eol crlf checkout policy"),
            CheckoutFormPolicy::Crlf
        );

        discovered
            .set_local_config_value("core.eol", "native")
            .required("set core eol native");
        assert_eq!(
            discovered
                .checkout_form_policy(path)
                .required("resolve core eol native checkout policy"),
            if cfg!(windows) {
                CheckoutFormPolicy::Crlf
            } else {
                CheckoutFormPolicy::Lf
            }
        );
        drop(repository);
    }

    #[test]
    fn checkout_policy_rejects_unsupported_filters() {
        let (test_repository, repository) = committed_test_repository("checkout-policy-filters");
        commit_file(
            &repository,
            ".gitattributes",
            "named.txt filter=lfs\ntrue.txt filter=true\ndiff.txt diff=custom\nencoded.txt working-tree-encoding=UTF-16\n",
        );
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let named = discovered
            .checkout_form_policy(Path::new("named.txt"))
            .required_err("named filter must be rejected");
        assert!(matches!(
            named,
            GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedFilter { filter })
                if filter == "lfs"
        ));

        let true_filter = discovered
            .checkout_form_policy(Path::new("true.txt"))
            .required_err("true filter must be rejected");
        assert!(matches!(
            true_filter,
            GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedFilter { filter })
                if filter == "true"
        ));

        let plain = discovered
            .checkout_form_policy(Path::new("plain.txt"))
            .required("plain checkout policy");
        assert_eq!(
            discovered
                .checkout_form_policy(Path::new("diff.txt"))
                .required("diff driver must not change checkout bytes"),
            plain
        );

        let encoded = discovered
            .checkout_form_policy(Path::new("encoded.txt"))
            .required_err("unsupported checkout integration must be rejected");
        assert!(matches!(
            encoded,
            GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedAttribute {
                attribute,
                value
            }) if attribute == "working-tree-encoding" && value == "UTF-16"
        ));
        drop(repository);
    }

    #[test]
    fn checkout_policy_rejects_malformed_attributes_and_config() {
        let (test_repository, repository) = committed_test_repository("checkout-policy-malformed");
        commit_file(&repository, ".gitattributes", "bad.txt eol=sideways\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let malformed_attribute = discovered
            .checkout_form_policy(Path::new("bad.txt"))
            .required_err("malformed eol attribute must be rejected");
        assert!(matches!(
            malformed_attribute,
            GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedAttribute {
                attribute,
                value
            }) if attribute == "eol" && value == "sideways"
        ));

        discovered
            .set_local_config_value("core.eol", "sideways")
            .required("set malformed core eol");
        let malformed_eol = discovered
            .checkout_form_policy(Path::new("plain.txt"))
            .required_err("malformed core eol must be rejected");
        assert!(matches!(
            malformed_eol,
            GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig { key, value })
                if key == "core.eol" && value == "sideways"
        ));

        discovered
            .unset_local_config_value("core.eol")
            .required("unset malformed core eol");
        discovered
            .set_local_config_value("core.autocrlf", "sideways")
            .required("set malformed core autocrlf");
        let malformed_autocrlf = discovered
            .checkout_form_policy(Path::new("plain.txt"))
            .required_err("malformed core autocrlf must be rejected");
        assert!(matches!(
            malformed_autocrlf,
            GitRepositoryError::CheckoutForm(CheckoutFormError::MalformedConfig { key, value })
                if key == "core.autocrlf" && value == "sideways"
        ));
        drop(repository);
    }

    #[test]
    fn blame_returns_committed_line_metadata_and_ignores_worktree_changes() {
        let (test_repository, repository) = committed_test_repository("blame-metadata");
        commit_file(&repository, "tracked.txt", "first\nsecond\n");
        let first = repository
            .head()
            .required("read first blame commit")
            .target()
            .required("read first blame commit target");
        commit_file(&repository, "tracked.txt", "first\nchanged\nthird\n");
        let second = repository
            .head()
            .required("read second blame commit")
            .target()
            .required("read second blame commit target");
        fs::write(
            test_repository.path().join("tracked.txt"),
            "unsaved\ncontent\n",
        )
        .required("write unsaved blame content");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .blame("tracked.txt", None)
            .required("blame committed file");

        assert_eq!(
            entries.iter().map(|entry| entry.line).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            entries.iter().map(|entry| entry.commit).collect::<Vec<_>>(),
            vec![first, second, second]
        );
        assert_eq!(entries[0].author.name, "Soda Test");
        assert_eq!(entries[0].author.email, "soda-test@example.invalid");
        assert!(entries[0].author.timestamp_seconds > 0);
        assert_eq!(entries[0].summary, "test");
        drop(repository);
    }

    #[test]
    fn blame_honors_selected_revision() {
        let (test_repository, repository) = committed_test_repository("blame-revision");
        commit_file(&repository, "tracked.txt", "first\nsecond\n");
        let first = repository
            .head()
            .required("read selected blame commit")
            .target()
            .required("read selected blame commit target");
        commit_file(&repository, "tracked.txt", "first\nchanged\nthird\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .blame("tracked.txt", Some(first))
            .required("blame selected revision");

        assert_eq!(
            entries.iter().map(|entry| entry.line).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            entries.iter().map(|entry| entry.commit).collect::<Vec<_>>(),
            vec![first, first]
        );
        assert!(entries.iter().all(|entry| entry.summary == "test"));
        drop(repository);
    }

    #[test]
    fn blame_translates_missing_path_error() {
        let (test_repository, repository) = committed_test_repository("blame-missing-path");
        commit_file(&repository, "tracked.txt", "content\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .blame("missing.txt", None)
            .required_err("missing blame path must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details)
                if details.code == "NotFound"
                    && details.message == "blame path not found: missing.txt"
        ));
        drop(repository);
    }

    #[test]
    fn blame_rejects_invalid_revision() {
        let (test_repository, repository) = committed_test_repository("blame-invalid-revision");
        commit_file(&repository, "tracked.txt", "content\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing blame revision");

        let error = discovered
            .blame("tracked.txt", Some(missing))
            .required_err("missing blame revision must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn remote_listing_returns_sorted_names_and_url_metadata() {
        let test_repository = TestRepository::new("remote-listing");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let zeta = repository
            .remote("zeta", "https://example.invalid/zeta.git")
            .required("create zeta remote");
        drop(zeta);
        let mut config = repository.config().required("read repository config");
        config
            .set_str("remote.zeta.pushurl", "ssh://example.invalid/zeta.git")
            .required("set zeta push URL");
        drop(config);
        repository
            .remote("alpha", "https://example.invalid/alpha.git")
            .required("create alpha remote");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered.list_remotes().required("list remotes"),
            vec![
                GitRemote {
                    name: "alpha".to_owned(),
                    fetch_url: "https://example.invalid/alpha.git".to_owned(),
                    push_url: None,
                },
                GitRemote {
                    name: "zeta".to_owned(),
                    fetch_url: "https://example.invalid/zeta.git".to_owned(),
                    push_url: Some("ssh://example.invalid/zeta.git".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn remote_listing_returns_empty_for_a_repository_without_remotes() {
        let test_repository = TestRepository::new("remote-listing-empty");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .list_remotes()
            .required("list empty remotes")
            .is_empty());
    }

    #[test]
    fn upstream_reference_returns_full_local_ref_for_dot_remote() {
        let (test_repository, repository) = committed_test_repository("upstream-local-ref");
        let head_name = repository
            .head()
            .required("read local upstream HEAD")
            .name()
            .required("local upstream HEAD has a name")
            .to_owned();
        let branch_name = head_name
            .strip_prefix("refs/heads/")
            .required("read local upstream branch name");
        let mut config = repository.config().required("read local upstream config");
        config
            .set_str(&format!("branch.{branch_name}.remote"), ".")
            .required("configure local upstream remote");
        config
            .set_str(
                &format!("branch.{branch_name}.merge"),
                &format!("refs/heads/{branch_name}"),
            )
            .required("configure local upstream merge");

        let discovered =
            GitRepository::discover(test_repository.path()).required("discover local upstream");
        assert_eq!(
            discovered
                .upstream_reference()
                .required("read local upstream reference"),
            Some(format!("refs/heads/{branch_name}"))
        );
    }

    #[test]
    fn fetch_remote_uses_configured_refspec_and_returns_fetch_head() {
        let remote_test_repository = TestRepository::new("fetch-configured-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare remote repository");
        let remote_tip = bare_commit(&remote, "main");

        let (local_test_repository, local) = committed_test_repository("fetch-configured-local");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read bare remote path");
        local
            .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
            .required("configure fetch remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .fetch_remote("origin", &[])
                .required("fetch configured remote"),
            Some(remote_tip)
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/remotes/origin/main")
                .required("read fetched remote-tracking branch")
                .target,
            Some(remote_tip)
        );

        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn fetch_remote_uses_explicit_branch_refspec_and_returns_fetched_tip() {
        let remote_test_repository = TestRepository::new("fetch-explicit-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare explicit remote repository");
        let remote_tip = bare_commit(&remote, "feature");

        let (local_test_repository, local) = committed_test_repository("fetch-explicit-local");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read explicit bare remote path");
        local
            .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
            .required("configure explicit fetch remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .fetch_remote(
                    "origin",
                    &["+refs/heads/feature:refs/remotes/origin/feature"],
                )
                .required("fetch explicit remote branch"),
            Some(remote_tip)
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/remotes/origin/feature")
                .required("read explicit remote-tracking branch")
                .target,
            Some(remote_tip)
        );

        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn https_remote_reaches_the_network_transport() {
        let listener =
            std::net::TcpListener::bind(("127.0.0.1", 0)).required("reserve a local HTTPS port");
        let port = listener
            .local_addr()
            .required("read reserved HTTPS port")
            .port();
        drop(listener);

        let mut remote = git2::Remote::create_detached(
            format!("https://127.0.0.1:{port}/repo.git").into_bytes(),
        )
        .required("create detached HTTPS remote");
        let error = remote
            .connect(git2::Direction::Fetch)
            .required_err("connect to closed local HTTPS endpoint");

        assert!(matches!(
            error.class(),
            git2::ErrorClass::Net | git2::ErrorClass::Os
        ));
    }

    #[test]
    fn fetch_remote_rejects_missing_remote_through_typed_remote_error() {
        let (test_repository, repository) = committed_test_repository("fetch-missing-remote");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing = discovered
            .fetch_remote("missing", &[])
            .required_err("missing remote must fail");
        assert!(matches!(missing, GitRepositoryError::Remote(_)));

        let empty = discovered
            .fetch_remote("", &[])
            .required_err("empty remote name must fail");
        assert!(matches!(
            empty,
            GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
        ));

        drop(discovered);
        drop(repository);
    }

    #[test]
    fn fetch_remote_preserves_local_head_and_local_ref_state() {
        let remote_test_repository = TestRepository::new("fetch-head-state-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare HEAD-state remote repository");
        bare_commit(&remote, "main");

        let (local_test_repository, local) = committed_test_repository("fetch-head-state-local");
        let before_head = local.head().required("read local HEAD before fetch");
        let before_head_name = before_head
            .name()
            .required("read local HEAD name before fetch")
            .to_owned();
        let before_head_target = before_head
            .target()
            .required("read local HEAD target before fetch");
        drop(before_head);
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read HEAD-state remote path");
        local
            .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
            .required("configure HEAD-state fetch remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        discovered
            .fetch_remote("origin", &[])
            .required("fetch without changing local HEAD state");

        let after_head = local.head().required("read local HEAD after fetch");
        assert_eq!(
            after_head
                .name()
                .required("read local HEAD name after fetch"),
            before_head_name
        );
        assert_eq!(after_head.target(), Some(before_head_target));
        drop(after_head);
        assert_eq!(
            discovered
                .resolve_reference(&before_head_name)
                .required("read local branch after fetch")
                .target,
            Some(before_head_target)
        );

        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn push_remote_uses_configured_refspec_to_publish_branch() {
        let remote_test_repository = TestRepository::new("push-configured-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare configured push remote repository");
        let (local_test_repository, local) = committed_test_repository("push-configured-local");
        let local_tip = local
            .head()
            .required("read configured push local HEAD")
            .target()
            .required("read configured push local HEAD target");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read configured push remote path");
        local
            .remote("origin", remote_url)
            .required("configure configured push remote");
        let mut config = local.config().required("read configured push config");
        config
            .set_str(
                "remote.origin.push",
                "refs/heads/master:refs/heads/published",
            )
            .required("configure configured push refspec");
        drop(config);
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        discovered
            .push_remote("origin", &[])
            .required("push configured remote refspec");

        assert_eq!(
            remote
                .find_reference("refs/heads/published")
                .required("read configured published branch")
                .target(),
            Some(local_tip)
        );

        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn push_remote_uses_explicit_branch_refspec_to_publish_branch() {
        let remote_test_repository = TestRepository::new("push-explicit-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare explicit push remote repository");
        let (local_test_repository, local) = committed_test_repository("push-explicit-local");
        let local_tip = local
            .head()
            .required("read explicit push local HEAD")
            .target()
            .required("read explicit push local HEAD target");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read explicit push remote path");
        local
            .remote("origin", remote_url)
            .required("configure explicit push remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        discovered
            .push_remote(
                "origin",
                &["refs/heads/master:refs/heads/explicit-published"],
            )
            .required("push explicit remote branch");

        assert_eq!(
            remote
                .find_reference("refs/heads/explicit-published")
                .required("read explicit published branch")
                .target(),
            Some(local_tip)
        );

        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn push_remote_rejects_missing_and_empty_remotes_through_typed_remote_errors() {
        let (test_repository, repository) = committed_test_repository("push-invalid-remote");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing = discovered
            .push_remote("missing", &[])
            .required_err("missing remote must fail");
        assert!(matches!(missing, GitRepositoryError::Remote(_)));

        let empty = discovered
            .push_remote("", &[])
            .required_err("empty remote name must fail");
        assert!(matches!(
            empty,
            GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
        ));

        drop(discovered);
        drop(repository);
    }

    #[test]
    fn push_remote_preserves_local_head_index_worktree_and_unrelated_refs() {
        let remote_test_repository = TestRepository::new("push-preservation-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare preservation push remote repository");
        let (local_test_repository, local) = committed_test_repository("push-preservation-local");
        let before_head = local.head().required("read preservation push HEAD");
        let before_head_name = before_head
            .name()
            .required("read preservation push HEAD name")
            .to_owned();
        let before_head_target = before_head
            .target()
            .required("read preservation push HEAD target");
        drop(before_head);
        local
            .reference(
                "refs/heads/unrelated",
                before_head_target,
                false,
                "create preservation push unrelated branch",
            )
            .required("create preservation push unrelated branch");
        fs::write(
            local_test_repository.path().join("tracked.txt"),
            b"preserved worktree bytes",
        )
        .required("write preservation push worktree bytes");
        fs::write(
            local_test_repository.path().join("staged.txt"),
            b"preserved staged bytes",
        )
        .required("write preservation push staged bytes");
        let mut index = local.index().required("read preservation push index");
        index
            .add_path(Path::new("staged.txt"))
            .required("stage preservation push file");
        index.write().required("write preservation push index");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read preservation push remote path");
        local
            .remote("origin", remote_url)
            .required("configure preservation push remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");
        let before_index = discovered
            .list_index_entries()
            .required("read preservation push index entries");
        let before_status = discovered
            .worktree_status()
            .required("read preservation push worktree status");
        let before_worktree_bytes = fs::read(local_test_repository.path().join("tracked.txt"))
            .required("read preservation push worktree bytes");

        discovered
            .push_remote("origin", &["refs/heads/master:refs/heads/published"])
            .required("push preservation remote branch");

        let after_head = local.head().required("read preserved push HEAD");
        assert_eq!(
            after_head.name().required("read preserved push HEAD name"),
            before_head_name
        );
        assert_eq!(after_head.target(), Some(before_head_target));
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read preserved push index entries"),
            before_index
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read preserved push worktree status"),
            before_status
        );
        assert_eq!(
            fs::read(local_test_repository.path().join("tracked.txt"))
                .required("read preserved push worktree bytes"),
            before_worktree_bytes
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/unrelated")
                .required("resolve preserved push unrelated branch")
                .target,
            Some(before_head_target)
        );
        assert_eq!(
            remote
                .find_reference("refs/heads/published")
                .required("read preservation published branch")
                .target(),
            Some(before_head_target)
        );

        drop(after_head);
        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn credential_descriptions_map_without_exposing_secrets() {
        let username = "auth-user";
        let password = "auth-password";
        let credential = GitCredential::UsernamePassword {
            username: username.to_owned(),
            password: password.to_owned(),
        };

        let debug = format!("{credential:?}");
        assert!(debug.contains(username));
        assert!(!debug.contains(password));
        credential
            .to_libgit_credential()
            .required("construct plaintext credential");
        GitCredential::Default
            .to_libgit_credential()
            .required("construct default credential");
        GitCredential::Username {
            username: username.to_owned(),
        }
        .to_libgit_credential()
        .required("construct username credential");
    }

    #[test]
    fn ssh_credential_construction_failure_is_typed_and_redacted() {
        let secret = "ssh-passphrase";
        let error = match (GitCredential::SshKey {
            username: "git".to_owned(),
            public_key: None,
            private_key: PathBuf::from("\0"),
            passphrase: Some(secret.to_owned()),
        })
        .to_libgit_credential()
        {
            Ok(_) => panic!("missing SSH key must fail"),
            Err(error) => error,
        };

        assert!(matches!(
            error,
            GitRepositoryError::Authentication(ref details)
                if details.code == "CredentialConstruction"
        ));
        assert!(!format!("{error:?}").contains(secret));
        assert!(!error.to_string().contains(secret));
    }

    #[test]
    fn owned_provider_receives_native_callback_arguments_and_translates_failures() {
        let mut provider = GitCredentialProvider::new(|url, username, allowed_types| {
            assert_eq!(url, "https://example.invalid/owner/repository.git");
            assert_eq!(username, Some("hint"));
            assert!(allowed_types.contains(git2::CredentialType::USERNAME));
            Err(GitAuthenticationError::Provider)
        });

        let error = provider
            .provide(
                "https://example.invalid/owner/repository.git",
                Some("hint"),
                git2::CredentialType::USERNAME,
            )
            .required_err("provider failure must be returned");

        assert!(matches!(
            error,
            GitRepositoryError::Authentication(details)
                if details.code == "CredentialProvider"
        ));
    }

    #[test]
    fn configured_https_provider_uses_git_helper_and_rejects_http_credentials() {
        let test_repository = TestRepository::new("credential-helper-config");
        let config_path = test_repository.path().join("credential-helper.config");
        fs::write(&config_path, b"").required("create isolated Git credential config");
        let credentials_path = test_repository.path().join("credentials");
        fs::write(
            &credentials_path,
            b"https://helper-user:helper-secret@example.invalid\n",
        )
        .required("write isolated Git credential store");
        let mut config =
            git2::Config::open(&config_path).required("open isolated Git credential helper config");
        config
            .set_str(
                "credential.helper",
                &format!("store --file={}", credentials_path.display()),
            )
            .required("configure isolated Git credential helper");
        let mut provider = super::git_config_credential_provider(config);

        let http_error = provider
            .provide(
                "http://example.invalid/owner/repository.git",
                None,
                git2::CredentialType::USER_PASS_PLAINTEXT,
            )
            .required_err("HTTP must not use the HTTPS credential helper");
        assert!(matches!(
            http_error,
            GitRepositoryError::Authentication(ref details)
                if details.code == "CredentialProvider"
        ));

        let credential = provider
            .provide(
                "https://example.invalid/owner/repository.git",
                None,
                git2::CredentialType::USER_PASS_PLAINTEXT,
            )
            .required("read credentials from the configured Git helper");
        assert_eq!(
            credential,
            GitCredential::UsernamePassword {
                username: "helper-user".to_owned(),
                password: "helper-secret".to_owned(),
            }
        );
        assert!(!format!("{credential:?}").contains("helper-secret"));
    }

    #[test]
    fn configured_credential_provider_uses_https_fetch_and_push_urls() {
        let test_repository = TestRepository::new("credential-helper-remote-urls");
        let repository =
            Repository::init(test_repository.path()).required("initialize helper test repository");
        repository
            .remote("origin", "https://fetch.example.invalid/repository.git")
            .required("configure HTTPS fetch URL");
        let mut config = repository.config().required("read helper test config");
        config
            .set_str(
                "remote.origin.pushurl",
                "https://push.example.invalid/repository.git",
            )
            .required("configure HTTPS push URL");
        drop(config);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .configured_credential_provider_for_remote("origin", git2::Direction::Fetch)
            .required("resolve HTTPS fetch credentials")
            .is_some());
        assert!(discovered
            .configured_credential_provider_for_remote("origin", git2::Direction::Push)
            .required("resolve HTTPS push credentials")
            .is_some());

        drop(discovered);
        drop(repository);
    }

    #[test]
    fn authenticated_remote_variants_preserve_local_transport_behavior() {
        let remote_test_repository = TestRepository::new("authenticated-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize authenticated bare remote repository");
        bare_commit(&remote, "main");

        let (local_test_repository, local) = committed_test_repository("authenticated-local");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read authenticated remote path");
        local
            .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
            .required("configure authenticated remote");
        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");

        discovered
            .fetch_remote_authenticated(
                "origin",
                &[],
                Some(GitCredentialProvider::new(|_, _, _| {
                    Ok(GitCredential::Default)
                })),
            )
            .required("fetch authenticated local remote");
        discovered
            .push_remote_authenticated(
                "origin",
                &["refs/heads/master:refs/heads/published"],
                Some(GitCredentialProvider::new(|_, _, _| {
                    Ok(GitCredential::Default)
                })),
            )
            .required("push authenticated local remote");

        assert!(remote.find_reference("refs/heads/published").is_ok());
        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn prune_remote_rejects_missing_and_empty_remotes_through_typed_remote_errors() {
        let (test_repository, repository) = committed_test_repository("prune-invalid-remote");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing = discovered
            .prune_remote("missing")
            .required_err("missing remote must fail");
        assert!(matches!(missing, GitRepositoryError::Remote(_)));

        let empty = discovered
            .prune_remote("")
            .required_err("empty remote name must fail");
        assert!(matches!(
            empty,
            GitRepositoryError::Remote(details) if details.code == "EmptyRemoteName"
        ));

        drop(discovered);
        drop(repository);
    }

    #[test]
    fn prune_remote_removes_stale_remote_tracking_ref_and_preserves_local_state() {
        let remote_test_repository = TestRepository::new("prune-preservation-remote");
        let remote = Repository::init_bare(remote_test_repository.path())
            .required("initialize bare prune remote repository");
        let remote_tip = bare_commit(&remote, "main");
        let (local_test_repository, local) = committed_test_repository("prune-preservation-local");
        let before_head = local.head().required("read prune HEAD before prune");
        let before_head_name = before_head
            .name()
            .required("read prune HEAD name before prune")
            .to_owned();
        let before_head_target = before_head
            .target()
            .required("read prune HEAD target before prune");
        drop(before_head);
        local
            .reference(
                "refs/heads/unrelated",
                before_head_target,
                false,
                "create prune unrelated branch",
            )
            .required("create prune unrelated branch");
        fs::write(
            local_test_repository.path().join("tracked.txt"),
            b"preserved prune worktree bytes",
        )
        .required("write prune worktree bytes");
        fs::write(
            local_test_repository.path().join("staged.txt"),
            b"preserved prune staged bytes",
        )
        .required("write prune staged bytes");
        let mut index = local.index().required("read prune index");
        index
            .add_path(Path::new("staged.txt"))
            .required("stage prune file");
        index.write().required("write prune index");
        let remote_url = remote_test_repository
            .path()
            .to_str()
            .required("read prune remote path");
        local
            .remote_with_fetch("origin", remote_url, "+refs/heads/*:refs/remotes/origin/*")
            .required("configure prune remote");
        let mut configured_remote = local.find_remote("origin").required("find prune remote");
        configured_remote
            .fetch::<&str>(&[], None, None)
            .required("establish prune remote-tracking ref");
        drop(configured_remote);
        assert_eq!(
            local
                .find_reference("refs/remotes/origin/main")
                .required("read established prune remote-tracking ref")
                .target(),
            Some(remote_tip)
        );

        let discovered = GitRepository::discover(local_test_repository.path()).required("discover");
        let before_index = discovered
            .list_index_entries()
            .required("read prune index entries before prune");
        let before_status = discovered
            .worktree_status()
            .required("read prune worktree status before prune");
        let before_worktree_bytes = fs::read(local_test_repository.path().join("tracked.txt"))
            .required("read prune worktree bytes before prune");

        let mut remote_branch = remote
            .find_reference("refs/heads/main")
            .required("find prune remote branch");
        remote_branch
            .delete()
            .required("remove prune remote branch");
        drop(remote_branch);

        discovered
            .prune_remote("origin")
            .required("prune stale remote-tracking ref");

        assert!(matches!(
            local.find_reference("refs/remotes/origin/main"),
            Err(error) if error.code() == git2::ErrorCode::NotFound
        ));
        let after_head = local.head().required("read prune HEAD after prune");
        assert_eq!(
            after_head
                .name()
                .required("read prune HEAD name after prune"),
            before_head_name
        );
        assert_eq!(after_head.target(), Some(before_head_target));
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read prune index entries after prune"),
            before_index
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read prune worktree status after prune"),
            before_status
        );
        assert_eq!(
            fs::read(local_test_repository.path().join("tracked.txt"))
                .required("read prune worktree bytes after prune"),
            before_worktree_bytes
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/unrelated")
                .required("resolve prune unrelated branch")
                .target,
            Some(before_head_target)
        );

        drop(after_head);
        drop(discovered);
        drop(local);
        drop(remote);
    }

    #[test]
    fn remote_branches_containing_returns_matching_refs_in_deterministic_order() {
        let (test_repository, repository) = committed_test_repository("remote-branches-containing");
        repository
            .remote("origin", "https://example.invalid/origin.git")
            .required("create origin remote");
        repository
            .remote("backup", "https://example.invalid/backup.git")
            .required("create backup remote");
        let base = repository
            .head()
            .required("read remote containment base")
            .target()
            .required("read remote containment base target");
        commit_file(&repository, "descendant.txt", "descendant");
        let descendant = repository
            .head()
            .required("read remote containment descendant")
            .target()
            .required("read remote containment descendant target");

        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create unrelated test signature");
        let tree_id = repository
            .treebuilder(None)
            .required("create unrelated tree builder")
            .write()
            .required("write unrelated test tree");
        let tree = repository
            .find_tree(tree_id)
            .required("find unrelated test tree");
        let unrelated = repository
            .commit(
                Some("refs/heads/unrelated"),
                &signature,
                &signature,
                "unrelated",
                &tree,
                &[],
            )
            .required("create unrelated test commit");

        repository
            .reference(
                "refs/remotes/origin/main",
                descendant,
                false,
                "create origin descendant remote branch",
            )
            .required("create origin descendant remote branch");
        repository
            .reference(
                "refs/remotes/origin/base",
                base,
                false,
                "create origin equal-tip remote branch",
            )
            .required("create origin equal-tip remote branch");
        repository
            .reference(
                "refs/remotes/backup/z-main",
                descendant,
                false,
                "create backup descendant remote branch",
            )
            .required("create backup descendant remote branch");
        repository
            .reference(
                "refs/remotes/origin/unrelated",
                unrelated,
                false,
                "create unrelated remote branch",
            )
            .required("create unrelated remote branch");
        repository
            .reference_symbolic(
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
                false,
                "create symbolic remote reference",
            )
            .required("create symbolic remote reference");
        drop(tree);

        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let expected = vec![
            "refs/remotes/backup/z-main".to_owned(),
            "refs/remotes/origin/base".to_owned(),
            "refs/remotes/origin/main".to_owned(),
        ];
        assert_eq!(
            discovered
                .remote_branches_containing(base)
                .required("find remote branches containing base"),
            expected
        );
        assert_eq!(
            discovered
                .remote_branches_containing(base)
                .required("repeat remote branch containment lookup"),
            expected
        );
        assert_eq!(discovered.info().head, before_head);
    }

    #[test]
    fn remote_branches_containing_rejects_missing_and_non_commit_inputs() {
        let (test_repository, repository) =
            committed_test_repository("remote-branches-containing-invalid-input");
        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit containment input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing containment input");

        let missing_error = discovered
            .remote_branches_containing(missing)
            .required_err("missing containment input must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let non_commit_error = discovered
            .remote_branches_containing(blob)
            .required_err("non-commit containment input must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn merge_base_returns_shared_ancestor_and_identical_commit_without_changing_head() {
        let (test_repository, repository) = committed_test_repository("merge-base-shared");
        let root = repository
            .head()
            .required("read merge-base root")
            .target()
            .required("read merge-base root target");
        let root_commit = repository
            .find_commit(root)
            .required("find merge-base root commit");
        let tree = root_commit.tree().required("read merge-base root tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let left = repository
            .commit(
                None,
                &signature,
                &signature,
                "merge-base left",
                &tree,
                &[&root_commit],
            )
            .required("create merge-base left commit");
        let right = repository
            .commit(
                None,
                &signature,
                &signature,
                "merge-base right",
                &tree,
                &[&root_commit],
            )
            .required("create merge-base right commit");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();

        assert_eq!(
            discovered
                .merge_base(left, right)
                .required("find merge-base shared ancestor"),
            root
        );
        assert_eq!(
            discovered
                .merge_base(left, left)
                .required("find merge-base of identical commits"),
            left
        );
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(
            repository
                .head()
                .required("read merge-base unchanged HEAD")
                .target(),
            Some(root)
        );
        drop(tree);
        drop(root_commit);
        drop(repository);
    }

    #[test]
    fn merge_base_reports_unrelated_histories() {
        let (test_repository, repository) = committed_test_repository("merge-base-unrelated");
        let root = repository
            .head()
            .required("read merge-base unrelated root")
            .target()
            .required("read merge-base unrelated root target");
        let root_commit = repository
            .find_commit(root)
            .required("find merge-base unrelated root commit");
        let tree = root_commit
            .tree()
            .required("read merge-base unrelated root tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let unrelated = repository
            .commit(
                None,
                &signature,
                &signature,
                "merge-base unrelated",
                &tree,
                &[],
            )
            .required("create merge-base unrelated commit");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .merge_base(root, unrelated)
            .required_err("unrelated histories must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        drop(tree);
        drop(root_commit);
        drop(repository);
    }

    #[test]
    fn merge_base_rejects_missing_and_non_commit_inputs() {
        let (test_repository, repository) = committed_test_repository("merge-base-invalid-input");
        let commit = repository
            .head()
            .required("read merge-base valid commit")
            .target()
            .required("read merge-base valid commit target");
        let blob = repository
            .blob(b"not a commit")
            .required("create merge-base non-commit input");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create merge-base missing input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_error = discovered
            .merge_base(missing, commit)
            .required_err("missing merge-base input must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let non_commit_error = discovered
            .merge_base(blob, commit)
            .required_err("non-commit merge-base input must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn is_ancestor_returns_expected_relationships_without_changing_head_or_references() {
        let (test_repository, repository) = committed_test_repository("is-ancestor-relationships");
        let root = repository
            .head()
            .required("read is-ancestor root")
            .target()
            .required("read is-ancestor root target");
        let root_commit = repository
            .find_commit(root)
            .required("find is-ancestor root commit");
        let tree = root_commit.tree().required("read is-ancestor root tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let descendant = repository
            .commit(
                None,
                &signature,
                &signature,
                "is-ancestor descendant",
                &tree,
                &[&root_commit],
            )
            .required("create is-ancestor descendant");
        let left = repository
            .commit(
                None,
                &signature,
                &signature,
                "is-ancestor left",
                &tree,
                &[&root_commit],
            )
            .required("create is-ancestor left");
        let right = repository
            .commit(
                None,
                &signature,
                &signature,
                "is-ancestor right",
                &tree,
                &[&root_commit],
            )
            .required("create is-ancestor right");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_reference_target = repository
            .head()
            .required("read is-ancestor HEAD before")
            .target();

        assert!(discovered
            .is_ancestor(root, root)
            .required("check equal is-ancestor commits"));
        assert!(discovered
            .is_ancestor(root, descendant)
            .required("check true is-ancestor relationship"));
        assert!(!discovered
            .is_ancestor(descendant, root)
            .required("check reverse is-ancestor relationship"));
        assert!(!discovered
            .is_ancestor(left, right)
            .required("check divergent is-ancestor commits"));
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            repository
                .head()
                .required("read is-ancestor HEAD after")
                .target(),
            before_reference_target
        );
        drop(tree);
        drop(root_commit);
        drop(repository);
    }

    #[test]
    fn is_ancestor_rejects_missing_and_non_commit_inputs() {
        let (test_repository, repository) = committed_test_repository("is-ancestor-invalid-input");
        let commit = repository
            .head()
            .required("read is-ancestor valid commit")
            .target()
            .required("read is-ancestor valid commit target");
        let blob = repository
            .blob(b"not a commit")
            .required("create is-ancestor non-commit input");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create is-ancestor missing input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_error = discovered
            .is_ancestor(missing, commit)
            .required_err("missing is-ancestor input must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let non_commit_error = discovered
            .is_ancestor(blob, commit)
            .required_err("non-commit is-ancestor input must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn rev_list_count_returns_commit_distance_without_changing_head_or_references() {
        let (test_repository, repository) =
            committed_test_repository("rev-list-count-relationships");
        let root = repository
            .head()
            .required("read rev-list-count root")
            .target()
            .required("read rev-list-count root target");
        let root_commit = repository
            .find_commit(root)
            .required("find rev-list-count root commit");
        let tree = root_commit.tree().required("read rev-list-count root tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create test signature");
        let linear = repository
            .commit(
                None,
                &signature,
                &signature,
                "rev-list-count linear",
                &tree,
                &[&root_commit],
            )
            .required("create rev-list-count linear commit");
        let linear_commit = repository
            .find_commit(linear)
            .required("find rev-list-count linear commit");
        let linear_tip = repository
            .commit(
                None,
                &signature,
                &signature,
                "rev-list-count linear tip",
                &tree,
                &[&linear_commit],
            )
            .required("create rev-list-count linear tip");
        let divergent = repository
            .commit(
                None,
                &signature,
                &signature,
                "rev-list-count divergent",
                &tree,
                &[&root_commit],
            )
            .required("create rev-list-count divergent commit");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read rev-list-count references before");

        assert_eq!(
            discovered
                .rev_list_count(root, root)
                .required("count equal rev-list-count commits"),
            0
        );
        assert_eq!(
            discovered
                .rev_list_count(root, linear_tip)
                .required("count linear rev-list-count commits"),
            2
        );
        assert_eq!(
            discovered
                .rev_list_count(linear, divergent)
                .required("count divergent rev-list-count commits"),
            1
        );
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read rev-list-count references after"),
            before_references
        );
        drop(tree);
        drop(linear_commit);
        drop(root_commit);
        drop(repository);
    }

    #[test]
    fn rev_list_count_rejects_missing_and_non_commit_inputs() {
        let (test_repository, repository) =
            committed_test_repository("rev-list-count-invalid-input");
        let commit = repository
            .head()
            .required("read rev-list-count valid commit")
            .target()
            .required("read rev-list-count valid commit target");
        let blob = repository
            .blob(b"not a commit")
            .required("create rev-list-count non-commit input");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create rev-list-count missing input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_error = discovered
            .rev_list_count(missing, commit)
            .required_err("missing rev-list-count input must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let non_commit_error = discovered
            .rev_list_count(blob, commit)
            .required_err("non-commit rev-list-count input must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn local_config_returns_a_value_from_the_repository_common_directory() {
        let test_repository = TestRepository::new("local-config-present");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        repository
            .config()
            .required("read repository config")
            .set_str("soda.local.test", "local-value")
            .required("set local config value");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_value("soda.local.test")
                .required("read local config value"),
            Some("local-value".to_owned())
        );
    }

    #[test]
    fn local_config_returns_none_for_a_missing_key() {
        let test_repository = TestRepository::new("local-config-missing");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_value("soda.local.missing")
                .required("read missing local config value"),
            None
        );
    }

    #[test]
    fn origin_url_returns_the_configured_repository_origin() {
        let test_repository = TestRepository::new("origin-url-present");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        repository
            .config()
            .required("read repository config")
            .set_str("remote.origin.url", "https://example.invalid/soda.git")
            .required("set repository origin URL");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .origin_url()
                .required("read repository origin URL"),
            Some("https://example.invalid/soda.git".to_owned())
        );
    }

    #[test]
    fn origin_url_returns_none_when_the_repository_origin_is_missing() {
        let test_repository = TestRepository::new("origin-url-missing");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .origin_url()
                .required("read missing repository origin URL"),
            None
        );
    }

    #[test]
    fn origin_url_does_not_modify_repository_configuration() {
        let test_repository = TestRepository::new("origin-url-read-only");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        repository
            .config()
            .required("read repository config")
            .set_str("remote.origin.url", "https://example.invalid/soda.git")
            .required("set repository origin URL");
        let config_path = repository.commondir().join("config");
        let before = fs::read(&config_path).required("read repository configuration before lookup");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .origin_url()
            .required("read repository origin URL");

        assert_eq!(
            fs::read(&config_path).required("read repository configuration after lookup"),
            before
        );
    }

    #[test]
    fn local_config_entry_returns_value_and_common_directory_origin() {
        let test_repository = TestRepository::new("local-config-entry-present");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        repository
            .config()
            .required("read repository config")
            .set_str("soda.local.entry", "entry-value")
            .required("set local config entry");
        let source_path = repository.commondir().join("config");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_entry("soda.local.entry")
                .required("read local config entry"),
            Some(GitConfigEntry {
                key: "soda.local.entry".to_owned(),
                value: Some("entry-value".to_owned()),
                source_path,
            })
        );
    }

    #[test]
    fn local_config_entry_preserves_an_explicit_empty_value() {
        let test_repository = TestRepository::new("local-config-entry-empty");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        repository
            .config()
            .required("read repository config")
            .set_str("soda.local.entry.empty", "")
            .required("set empty local config entry");
        let source_path = repository.commondir().join("config");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_entry("soda.local.entry.empty")
                .required("read empty local config entry"),
            Some(GitConfigEntry {
                key: "soda.local.entry.empty".to_owned(),
                value: Some(String::new()),
                source_path,
            })
        );
    }

    #[test]
    fn local_config_entry_returns_none_for_a_valueless_key() {
        let test_repository = TestRepository::new("local-config-entry-valueless");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let config_path = repository.commondir().join("config");
        let mut config = fs::read_to_string(&config_path).required("read repository config");
        config.push_str("\n[soda]\n\tvalueless\n");
        fs::write(&config_path, config).required("write valueless local config entry");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_entry("soda.valueless")
                .required("read valueless local config entry")
                .map(|entry| entry.value),
            Some(None)
        );
    }

    #[test]
    fn local_config_entry_returns_none_for_a_missing_key() {
        let test_repository = TestRepository::new("local-config-entry-missing");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .local_config_entry("soda.local.entry.missing")
                .required("read missing local config entry"),
            None
        );
    }

    #[test]
    fn local_config_reports_an_invalid_repository_config() {
        let test_repository = TestRepository::new("local-config-invalid");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        fs::write(
            test_repository.path().join(".git").join("config"),
            "[core\n",
        )
        .required("write invalid repository config");

        let error = discovered
            .local_config_value("soda.local.test")
            .required_err("invalid repository config must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Config(details) if !details.message.is_empty()
        ));
    }

    #[test]
    fn local_config_entries_returns_sorted_last_wins_values_and_value_states() {
        let test_repository = TestRepository::new("local-config-entries-values");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let source_path = repository.commondir().join("config");
        fs::write(
            &source_path,
            "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n[soda]\n\tZeta = zeta-value\n\talpha = alpha-value\n\tDuplicate = first-value\n\tduplicate = second-value\n\tempty =\n\tvalueless\n",
        )
        .required("write local config entries");
        drop(repository);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .local_config_entries()
            .required("read local config entries");

        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.key.as_str(), entry.value.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("core.bare", Some("false")),
                ("core.filemode", Some("true")),
                ("core.logallrefupdates", Some("true")),
                ("core.repositoryformatversion", Some("0")),
                ("soda.alpha", Some("alpha-value")),
                ("soda.duplicate", Some("second-value")),
                ("soda.empty", Some("")),
                ("soda.valueless", None),
                ("soda.zeta", Some("zeta-value")),
            ]
        );
        assert!(entries.iter().all(|entry| entry.source_path == source_path));
    }

    #[test]
    fn local_config_entries_returns_a_config_error_for_a_missing_file() {
        let test_repository = TestRepository::new("local-config-entries-missing");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let source_path = repository.commondir().join("config");
        drop(repository);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        fs::remove_file(source_path).required("remove local config");

        let error = discovered
            .local_config_entries()
            .required_err("missing local config must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Config(details) if !details.message.is_empty()
        ));
    }

    #[test]
    fn local_config_entries_returns_a_config_error_for_an_invalid_file() {
        let test_repository = TestRepository::new("local-config-entries-invalid");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let source_path = repository.commondir().join("config");
        drop(repository);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        fs::write(source_path, "[core\n").required("write invalid local config");

        let error = discovered
            .local_config_entries()
            .required_err("invalid local config must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Config(details) if !details.message.is_empty()
        ));
    }

    #[test]
    fn commit_log_orders_commits_and_honors_start_and_limit() {
        let (test_repository, repository) = committed_test_repository("commit-log-order");
        let first = repository
            .head()
            .required("read first test HEAD")
            .target()
            .required("read first test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second = repository
            .head()
            .required("read second test HEAD")
            .target()
            .required("read second test HEAD target");
        commit_file(&repository, "tracked.txt", "third");
        let third = repository
            .head()
            .required("read third test HEAD")
            .target()
            .required("read third test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let commits = discovered
            .list_commits(None, 10)
            .required("list commits from HEAD");
        assert_eq!(
            commits.iter().map(|commit| commit.oid).collect::<Vec<_>>(),
            vec![third, second, first]
        );
        assert_eq!(commits[0].parent_oids, vec![second]);
        assert_eq!(commits[0].message, "test");
        assert_eq!(commits[0].summary, "test");
        assert_eq!(commits[0].author.name, "Soda Test");
        assert_eq!(commits[0].author.email, "soda-test@example.invalid");
        assert_eq!(commits[0].committer.name, "Soda Test");
        assert_eq!(commits[0].committer.email, "soda-test@example.invalid");

        let from_second = discovered
            .list_commits(Some(second), 10)
            .required("list commits from explicit start");
        assert_eq!(
            from_second
                .iter()
                .map(|commit| commit.oid)
                .collect::<Vec<_>>(),
            vec![second, first]
        );
        let limited = discovered
            .list_commits(None, 2)
            .required("list commits with a limit");
        assert_eq!(
            limited.iter().map(|commit| commit.oid).collect::<Vec<_>>(),
            vec![third, second]
        );
        drop(repository);
    }

    #[test]
    fn commit_log_zero_limit_returns_empty_without_reading_head() {
        let test_repository = TestRepository::new("commit-log-zero-limit");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .list_commits(None, 0)
            .required("list zero commits")
            .is_empty());
    }

    #[test]
    fn commit_log_rejects_missing_and_non_commit_starts() {
        let (test_repository, repository) = committed_test_repository("commit-log-invalid-start");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object ID");

        let missing_error = discovered
            .list_commits(Some(missing), 1)
            .required_err("missing commit start must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create blob object");
        let non_commit_error = discovered
            .list_commits(Some(blob), 1)
            .required_err("non-commit start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn commit_log_rejects_an_unborn_head() {
        let test_repository = TestRepository::new("commit-log-unborn");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .list_commits(None, 1)
            .required_err("unborn HEAD must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
    }

    #[test]
    fn count_commits_counts_explicit_start_and_head_without_mutating_refs() {
        let (test_repository, repository) = committed_test_repository("count-commits-valid");
        commit_file(&repository, "tracked.txt", "second");
        let second = repository
            .head()
            .required("read second count-commits HEAD")
            .target()
            .required("read second count-commits HEAD target");
        commit_file(&repository, "tracked.txt", "third");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read count-commits references before");

        assert_eq!(
            discovered
                .count_commits(Some(second))
                .required("count commits from explicit start"),
            2
        );
        assert_eq!(
            discovered
                .count_commits(None)
                .required("count commits from HEAD"),
            3
        );
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read count-commits references after"),
            before_references
        );
    }

    #[test]
    fn count_commits_rejects_missing_non_commit_and_unborn_head() {
        let (test_repository, repository) = committed_test_repository("count-commits-invalid");
        let commit = repository
            .head()
            .required("read count-commits valid commit")
            .target()
            .required("read count-commits valid commit target");
        let blob = repository
            .blob(b"not a commit")
            .required("create count-commits non-commit");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create count-commits missing object ID");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_error = discovered
            .count_commits(Some(missing))
            .required_err("missing count-commits start must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let non_commit_error = discovered
            .count_commits(Some(blob))
            .required_err("non-commit count-commits start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert_eq!(
            discovered
                .count_commits(Some(commit))
                .required("count valid count-commits start"),
            1
        );
        drop(repository);

        let unborn_repository = TestRepository::new("count-commits-unborn");
        Repository::init(unborn_repository.path()).required("initialize unborn repository");
        let discovered_unborn =
            GitRepository::discover(unborn_repository.path()).required("discover unborn");
        let unborn_error = discovered_unborn
            .count_commits(None)
            .required_err("unborn count-commits HEAD must fail");
        assert!(matches!(
            unborn_error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
    }

    #[test]
    fn first_commit_returns_root_of_linear_history() {
        let (test_repository, repository) = committed_test_repository("first-commit-root");
        let root = repository
            .head()
            .required("read first-commit root HEAD")
            .target()
            .required("read first-commit root HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        commit_file(&repository, "tracked.txt", "third");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered.first_commit().required("find first commit"),
            Some(root)
        );
    }

    #[test]
    fn first_commit_returns_last_root_from_merge_history() {
        let (test_repository, repository) = committed_test_repository("first-commit-merge-roots");
        let first_root = repository
            .head()
            .required("read first-commit merge HEAD")
            .peel_to_commit()
            .required("read first-commit merge root");
        let signature = Signature::new(
            "Soda Test",
            "soda-test@example.invalid",
            &git2::Time::new(1, 0),
        )
        .required("create first-commit merge side signature");
        let tree_id = repository
            .treebuilder(None)
            .required("create first-commit merge tree builder")
            .write()
            .required("write first-commit merge tree");
        let tree = repository
            .find_tree(tree_id)
            .required("find first-commit merge tree");
        let second_root = repository
            .commit(
                Some("refs/heads/first-commit-side"),
                &signature,
                &signature,
                "side root",
                &tree,
                &[],
            )
            .required("create first-commit merge side root");
        let second_root_commit = repository
            .find_commit(second_root)
            .required("find first-commit merge side root");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "merge roots",
                &tree,
                &[&first_root, &second_root_commit],
            )
            .required("create first-commit merge commit");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .first_commit()
                .required("find first commit from merge roots"),
            Some(second_root)
        );
    }

    #[test]
    fn first_commit_does_not_mutate_refs_or_head() {
        let (test_repository, repository) = committed_test_repository("first-commit-state");
        commit_file(&repository, "tracked.txt", "second");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read first-commit references before");

        discovered
            .first_commit()
            .required("find first commit without mutation");

        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read first-commit references after"),
            before_references
        );
    }

    #[test]
    fn first_commit_rejects_an_unborn_head() {
        let test_repository = TestRepository::new("first-commit-unborn");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .first_commit()
            .required_err("unborn first-commit HEAD must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
    }

    #[test]
    fn first_commit_rejects_a_non_commit_head_object() {
        let (test_repository, repository) = committed_test_repository("first-commit-invalid");
        let branch = repository
            .head()
            .required("read first-commit invalid HEAD")
            .name()
            .required("read first-commit invalid HEAD name")
            .to_owned();
        let blob = repository
            .blob(b"not a commit")
            .required("create first-commit non-commit");
        repository
            .reference(&branch, blob, true, "set invalid first-commit HEAD")
            .required("set invalid first-commit HEAD");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .first_commit()
            .required_err("non-commit first-commit HEAD must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
    }

    #[test]
    fn tree_listing_returns_all_nested_entries_in_path_order_with_metadata() {
        let (test_repository, repository) = committed_test_repository("tree-listing-order");
        commit_file(&repository, "z.txt", "z");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/b.txt", "b");
        commit_file(&repository, "nested/a.txt", "a");
        commit_file(&repository, "a.txt", "a-root");
        let head = repository
            .head()
            .required("read tree-listing test HEAD")
            .target()
            .required("read tree-listing test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered.list_tree(head).required("list commit tree");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            vec!["a.txt", "nested", "nested/a.txt", "nested/b.txt", "z.txt",]
        );
        assert_eq!(entries[0].mode, 0o100644);
        assert_eq!(entries[0].kind, Some(git2::ObjectType::Blob));
        assert_eq!(entries[1].mode, 0o040000);
        assert_eq!(entries[1].kind, Some(git2::ObjectType::Tree));
        assert_eq!(entries[2].mode, 0o100644);
        assert_eq!(entries[2].kind, Some(git2::ObjectType::Blob));
        assert_eq!(entries[3].mode, 0o100644);
        assert_eq!(entries[3].kind, Some(git2::ObjectType::Blob));
        assert_eq!(entries[4].mode, 0o100644);
        assert_eq!(entries[4].kind, Some(git2::ObjectType::Blob));

        assert_eq!(
            entries
                .iter()
                .find(|entry| entry.path == "nested/a.txt")
                .required("find nested file entry")
                .oid,
            repository
                .blob(b"a")
                .required("create expected nested blob")
        );
        drop(repository);
    }

    #[test]
    fn tree_listing_rejects_missing_and_non_commit_objects() {
        let (test_repository, repository) = committed_test_repository("tree-listing-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object ID");

        let missing_error = discovered
            .list_tree(missing)
            .required_err("missing tree-listing start must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit tree-listing object");
        let non_commit_error = discovered
            .list_tree(blob)
            .required_err("non-commit tree-listing start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn tree_path_returns_nested_file_and_directory_entries() {
        let (test_repository, repository) = committed_test_repository("tree-path-entries");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/file.txt", "contents");
        let head = repository
            .head()
            .required("read tree-path test HEAD")
            .target()
            .required("read tree-path test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let file = discovered
            .tree_path(head, Path::new("nested/file.txt"))
            .required("look up nested file")
            .required("nested file entry must exist");
        assert_eq!(file.path, "nested/file.txt");
        assert_eq!(
            file.oid,
            repository
                .blob(b"contents")
                .required("create expected blob")
        );
        assert_eq!(file.mode, 0o100644);
        assert_eq!(file.kind, Some(git2::ObjectType::Blob));

        let directory = discovered
            .tree_path(head, Path::new("nested"))
            .required("look up nested directory")
            .required("nested directory entry must exist");
        assert_eq!(directory.path, "nested");
        assert_eq!(directory.mode, 0o040000);
        assert_eq!(directory.kind, Some(git2::ObjectType::Tree));
        drop(repository);
    }

    #[test]
    fn tree_path_returns_none_for_a_missing_entry() {
        let (test_repository, repository) = committed_test_repository("tree-path-missing");
        let head = repository
            .head()
            .required("read tree-path missing-entry HEAD")
            .target()
            .required("read tree-path missing-entry HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .tree_path(head, Path::new("missing/file.txt"))
            .required("look up missing tree path")
            .is_none());
        drop(repository);
    }

    #[test]
    fn tree_path_rejects_missing_and_non_commit_objects() {
        let (test_repository, repository) = committed_test_repository("tree-path-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object ID");

        let missing_error = discovered
            .tree_path(missing, Path::new("file.txt"))
            .required_err("missing tree-path start must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit tree-path object");
        let non_commit_error = discovered
            .tree_path(blob, Path::new("file.txt"))
            .required_err("non-commit tree-path start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn lookup_tree_entries_at_batch_returns_sorted_unique_typed_entries_and_preserves_refs() {
        let (test_repository, repository) =
            committed_test_repository("lookup-tree-entries-at-batch");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/file.txt", "contents");
        let head = repository
            .head()
            .required("read lookup-tree-entries-at-batch HEAD")
            .target()
            .required("read lookup-tree-entries-at-batch HEAD target");
        let expected_blob = repository
            .blob(b"contents")
            .required("create expected lookup-tree-entries-at-batch blob");
        let expected_directory = repository
            .find_commit(head)
            .required("find lookup-tree-entries-at-batch commit")
            .tree()
            .required("read lookup-tree-entries-at-batch tree")
            .get_path(Path::new("nested"))
            .required("find lookup-tree-entries-at-batch directory")
            .id();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read lookup-tree-entries-at-batch references before");

        assert!(discovered
            .lookup_tree_entries_at_batch(head, &[])
            .required("look up an empty tree-entry batch")
            .is_empty());

        let paths = vec![
            PathBuf::from("nested/file.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
            PathBuf::from("a-missing.txt"),
        ];
        let result = discovered
            .lookup_tree_entries_at_batch(head, &paths)
            .required("look up tree entries at commit in a batch");

        assert_eq!(
            result.keys().cloned().collect::<Vec<_>>(),
            vec![
                PathBuf::from("a-missing.txt"),
                PathBuf::from("missing.txt"),
                PathBuf::from("nested"),
                PathBuf::from("nested/file.txt"),
            ]
        );
        assert_eq!(result.len(), 4);
        assert_eq!(
            result[Path::new("nested/file.txt")],
            Some(GitTreeEntry {
                path: "nested/file.txt".to_owned(),
                oid: expected_blob,
                mode: 0o100644,
                kind: Some(git2::ObjectType::Blob),
            })
        );
        assert_eq!(
            result[Path::new("nested")],
            Some(GitTreeEntry {
                path: "nested".to_owned(),
                oid: expected_directory,
                mode: 0o040000,
                kind: Some(git2::ObjectType::Tree),
            })
        );
        assert_eq!(result[Path::new("missing.txt")], None);
        assert_eq!(result[Path::new("a-missing.txt")], None);
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read lookup-tree-entries-at-batch references after"),
            before_references
        );
        drop(repository);
    }

    #[test]
    fn lookup_tree_entries_at_batch_rejects_missing_and_non_commit_objects() {
        let (test_repository, repository) =
            committed_test_repository("lookup-tree-entries-at-batch-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing lookup-tree-entries-at-batch object ID");

        let missing_error = discovered
            .lookup_tree_entries_at_batch(missing, &[PathBuf::from("file.txt")])
            .required_err("missing lookup-tree-entries-at-batch commit must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit lookup-tree-entries-at-batch object");
        let non_commit_error = discovered
            .lookup_tree_entries_at_batch(blob, &[PathBuf::from("file.txt")])
            .required_err("non-commit lookup-tree-entries-at-batch start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn lookup_blob_at_returns_blob_oid_and_none_for_directories_and_missing_paths() {
        let (test_repository, repository) = committed_test_repository("lookup-blob-at-entries");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/file.txt", "contents");
        let head = repository
            .head()
            .required("read lookup-blob-at HEAD")
            .target()
            .required("read lookup-blob-at HEAD target");
        let expected_blob = repository
            .blob(b"contents")
            .required("create expected lookup-blob-at blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read lookup-blob-at references before");

        assert_eq!(
            discovered
                .lookup_blob_at(head, Path::new("nested/file.txt"))
                .required("look up blob at commit"),
            Some(expected_blob)
        );
        assert_eq!(
            discovered
                .lookup_blob_at(head, Path::new("nested"))
                .required("look up directory at commit"),
            None
        );
        assert_eq!(
            discovered
                .lookup_blob_at(head, Path::new("missing/file.txt"))
                .required("look up missing path at commit"),
            None
        );
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read lookup-blob-at references after"),
            before_references
        );
        drop(repository);
    }

    #[test]
    fn lookup_blob_at_rejects_missing_and_non_commit_objects() {
        let (test_repository, repository) = committed_test_repository("lookup-blob-at-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing lookup-blob-at object ID");

        let missing_error = discovered
            .lookup_blob_at(missing, Path::new("file.txt"))
            .required_err("missing lookup-blob-at commit must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit lookup-blob-at object");
        let non_commit_error = discovered
            .lookup_blob_at(blob, Path::new("file.txt"))
            .required_err("non-commit lookup-blob-at start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn head_blob_reads_exact_bytes_and_returns_none_for_missing_paths() {
        let (test_repository, repository) = committed_test_repository("head-blob-basic");
        commit_file(&repository, "tracked.txt", "stored bytes\0exact");
        let expected_head = repository
            .head()
            .required("read head-blob HEAD")
            .target()
            .required("read head-blob HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered.head_commit().required("resolve head commit"),
            expected_head
        );
        assert_eq!(
            discovered
                .read_blob_at_head(Path::new("tracked.txt"))
                .required("read HEAD blob"),
            Some(b"stored bytes\0exact".to_vec())
        );
        assert_eq!(
            discovered
                .read_blob_at_head(Path::new("missing.txt"))
                .required("read missing HEAD blob"),
            None
        );
        drop(repository);
    }

    #[test]
    fn head_blob_rejects_invalid_and_unborn_heads() {
        let unborn_repository = TestRepository::new("head-blob-unborn");
        Repository::init(unborn_repository.path()).required("initialize unborn repository");
        let discovered_unborn =
            GitRepository::discover(unborn_repository.path()).required("discover unborn");

        let unborn_error = discovered_unborn
            .read_blob_at_head(Path::new("tracked.txt"))
            .required_err("unborn HEAD blob must fail");
        assert!(matches!(
            unborn_error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));

        let (test_repository, repository) = committed_test_repository("head-blob-invalid");
        let branch = repository
            .head()
            .required("read invalid head-blob HEAD")
            .name()
            .required("read invalid head-blob HEAD name")
            .to_owned();
        let blob = repository
            .blob(b"not a commit")
            .required("create invalid head-blob HEAD object");
        repository
            .reference(&branch, blob, true, "set invalid head-blob HEAD")
            .required("set invalid head-blob HEAD");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let invalid_error = discovered
            .read_blob_at_head(Path::new("tracked.txt"))
            .required_err("invalid HEAD blob must fail");
        assert!(matches!(
            invalid_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn head_worktree_form_converts_crlf_without_reading_worktree_bytes() {
        let (test_repository, repository) = committed_test_repository("head-worktree-form-crlf");
        commit_file(&repository, "tracked.txt", "first\nsecond\n");
        commit_file(&repository, ".gitattributes", "tracked.txt eol=crlf\n");
        fs::write(
            test_repository.path().join("tracked.txt"),
            "worktree bytes\n",
        )
        .required("write head-worktree-form worktree bytes");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .read_head_worktree_form(Path::new("tracked.txt"))
                .required("read HEAD worktree form"),
            Some(b"first\r\nsecond\r\n".to_vec())
        );
    }

    #[test]
    fn head_worktree_form_returns_none_for_missing_head_paths() {
        let (test_repository, repository) = committed_test_repository("head-worktree-form-missing");
        commit_file(&repository, "tracked.txt", "tracked\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .read_head_worktree_form(Path::new("missing.txt"))
                .required("read missing HEAD worktree form"),
            None
        );
    }

    #[test]
    fn head_worktree_form_preserves_text_false_bytes() {
        let (test_repository, repository) =
            committed_test_repository("head-worktree-form-preserve");
        commit_file(&repository, "raw.txt", "first\r\nsecond\nthird\r");
        commit_file(&repository, ".gitattributes", "raw.txt text=false\n");
        fs::write(test_repository.path().join("raw.txt"), "worktree bytes\n")
            .required("write preserve-mode worktree bytes");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .read_head_worktree_form(Path::new("raw.txt"))
                .required("read preserved HEAD worktree form"),
            Some(b"first\r\nsecond\nthird\r".to_vec())
        );
    }

    #[test]
    fn head_worktree_form_propagates_unsupported_filters() {
        let (test_repository, repository) = committed_test_repository("head-worktree-form-filter");
        commit_file(&repository, "named.txt", "stored\n");
        commit_file(&repository, ".gitattributes", "named.txt filter=lfs\n");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .read_head_worktree_form(Path::new("named.txt"))
            .required_err("unsupported HEAD worktree filter must fail");
        assert!(matches!(
            error,
            GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedFilter { filter })
                if filter == "lfs"
        ));
    }

    #[test]
    fn file_mode_reads_head_tree_and_worktree_metadata() {
        let (test_repository, repository) = committed_test_repository("file-mode");
        let regular_blob = repository
            .blob(b"regular")
            .required("create regular mode blob");
        let executable_blob = repository
            .blob(b"executable")
            .required("create executable mode blob");
        let symlink_blob = repository
            .blob(b"regular.txt")
            .required("create symlink mode blob");
        let nested_blob = repository
            .blob(b"nested")
            .required("create nested mode blob");
        let mut nested_tree_builder = repository
            .treebuilder(None)
            .required("create nested mode tree builder");
        nested_tree_builder
            .insert("nested.txt", nested_blob, 0o100644)
            .required("add nested mode file");
        let nested_tree_id = nested_tree_builder
            .write()
            .required("write nested mode tree");
        drop(nested_tree_builder);

        let mut tree_builder = repository
            .treebuilder(None)
            .required("create file mode tree builder");
        tree_builder
            .insert("regular.txt", regular_blob, 0o100644)
            .required("add regular mode file");
        tree_builder
            .insert("executable.txt", executable_blob, 0o100755)
            .required("add executable mode file");
        tree_builder
            .insert("link", symlink_blob, 0o120000)
            .required("add symlink mode file");
        tree_builder
            .insert("nested", nested_tree_id, 0o040000)
            .required("add directory mode entry");
        let tree_id = tree_builder.write().required("write file mode tree");
        drop(tree_builder);
        let tree = repository
            .find_tree(tree_id)
            .required("find file mode tree");
        let parent = repository
            .head()
            .required("read file mode parent")
            .peel_to_commit()
            .required("find file mode parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create file mode signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "file modes",
                &tree,
                &[&parent],
            )
            .required("create file mode commit");
        drop(parent);
        drop(tree);

        let worktree = repository
            .workdir()
            .required("file mode repository has a worktree")
            .to_path_buf();
        fs::write(worktree.join("regular.txt"), "regular").required("write regular worktree file");
        fs::write(worktree.join("executable.txt"), "executable")
            .required("write executable worktree file");
        fs::create_dir_all(worktree.join("nested")).required("create worktree mode directory");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let executable_path = worktree.join("executable.txt");
            let mut permissions = fs::metadata(&executable_path)
                .required("read executable worktree permissions")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&executable_path, permissions)
                .required("set executable worktree permissions");
            std::os::unix::fs::symlink("regular.txt", worktree.join("link"))
                .required("create worktree symlink");
        }

        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        assert_eq!(
            discovered
                .read_head_file_mode(Path::new("regular.txt"))
                .required("read regular HEAD file mode"),
            GitFileMode::Regular
        );
        assert_eq!(
            discovered
                .read_head_file_mode(Path::new("executable.txt"))
                .required("read executable HEAD file mode"),
            GitFileMode::Executable
        );
        assert_eq!(
            discovered
                .read_head_file_mode(Path::new("link"))
                .required("read symlink HEAD file mode"),
            GitFileMode::Symlink
        );
        assert_eq!(
            discovered
                .read_head_file_mode(Path::new("nested"))
                .required("read directory HEAD file mode"),
            GitFileMode::Directory
        );
        assert_eq!(
            discovered
                .read_head_file_mode(Path::new("missing.txt"))
                .required("read missing HEAD file mode"),
            GitFileMode::Missing
        );

        assert_eq!(
            discovered
                .read_worktree_file_mode(Path::new("regular.txt"))
                .required("read regular worktree file mode"),
            GitFileMode::Regular
        );
        assert_eq!(
            discovered
                .read_worktree_file_mode(Path::new("executable.txt"))
                .required("read executable worktree file mode"),
            if cfg!(unix) {
                GitFileMode::Executable
            } else {
                GitFileMode::Regular
            }
        );
        #[cfg(unix)]
        assert_eq!(
            discovered
                .read_worktree_file_mode(Path::new("link"))
                .required("read symlink worktree file mode"),
            GitFileMode::Symlink
        );
        assert_eq!(
            discovered
                .read_worktree_file_mode(Path::new("nested"))
                .required("read directory worktree file mode"),
            GitFileMode::Directory
        );
        assert_eq!(
            discovered
                .read_worktree_file_mode(Path::new("missing.txt"))
                .required("read missing worktree file mode"),
            GitFileMode::Missing
        );

        let error = discovered
            .read_head_file_mode(Path::new("../regular.txt"))
            .required_err("invalid file mode path must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "InvalidPath"
        ));
        drop(repository);
    }

    #[test]
    fn lookup_blobs_at_batch_returns_sorted_unique_blob_directory_and_missing_entries() {
        let (test_repository, repository) = committed_test_repository("lookup-blobs-at-batch");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/file.txt", "contents");
        let head = repository
            .head()
            .required("read lookup-blobs-at-batch HEAD")
            .target()
            .required("read lookup-blobs-at-batch HEAD target");
        let expected_blob = repository
            .blob(b"contents")
            .required("create expected lookup-blobs-at-batch blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read lookup-blobs-at-batch references before");
        let paths = vec![
            PathBuf::from("nested/file.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
            PathBuf::from("a-missing.txt"),
        ];

        let result = discovered
            .lookup_blobs_at_batch(head, &paths)
            .required("look up blobs at commit in a batch");

        assert_eq!(
            result.keys().cloned().collect::<Vec<_>>(),
            vec![
                PathBuf::from("a-missing.txt"),
                PathBuf::from("missing.txt"),
                PathBuf::from("nested"),
                PathBuf::from("nested/file.txt"),
            ]
        );
        assert_eq!(result.len(), 4);
        assert_eq!(result[Path::new("nested/file.txt")], Some(expected_blob));
        assert_eq!(result[Path::new("nested")], None);
        assert_eq!(result[Path::new("missing.txt")], None);
        assert_eq!(result[Path::new("a-missing.txt")], None);
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read lookup-blobs-at-batch references after"),
            before_references
        );
        drop(repository);
    }

    #[test]
    fn lookup_blobs_at_batch_returns_empty_and_rejects_invalid_commits() {
        let (test_repository, repository) =
            committed_test_repository("lookup-blobs-at-batch-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        assert!(discovered
            .lookup_blobs_at_batch(
                repository
                    .head()
                    .required("read HEAD")
                    .target()
                    .required("read HEAD target"),
                &[]
            )
            .required("look up an empty batch")
            .is_empty());

        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing lookup-blobs-at-batch object ID");
        let missing_error = discovered
            .lookup_blobs_at_batch(missing, &[PathBuf::from("file.txt")])
            .required_err("missing lookup-blobs-at-batch commit must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit lookup-blobs-at-batch object");
        let non_commit_error = discovered
            .lookup_blobs_at_batch(blob, &[PathBuf::from("file.txt")])
            .required_err("non-commit lookup-blobs-at-batch start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn read_blobs_at_batch_returns_sorted_unique_contents_and_none_entries() {
        let (test_repository, repository) = committed_test_repository("read-blobs-at-batch");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create nested test directory");
        commit_file(&repository, "nested/file.txt", "contents");
        let head = repository
            .head()
            .required("read read-blobs-at-batch HEAD")
            .target()
            .required("read read-blobs-at-batch HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let before_head_name = discovered.info().head_name.clone();
        let before_references = discovered
            .list_references("refs/")
            .required("read read-blobs-at-batch references before");
        let paths = vec![
            PathBuf::from("nested/file.txt"),
            PathBuf::from("missing.txt"),
            PathBuf::from("nested"),
            PathBuf::from("nested/file.txt"),
            PathBuf::from("a-missing.txt"),
        ];

        let result = discovered
            .read_blobs_at_batch(head, &paths)
            .required("read blobs at commit in a batch");

        assert_eq!(
            result.keys().cloned().collect::<Vec<_>>(),
            vec![
                PathBuf::from("a-missing.txt"),
                PathBuf::from("missing.txt"),
                PathBuf::from("nested"),
                PathBuf::from("nested/file.txt"),
            ]
        );
        assert_eq!(result.len(), 4);
        assert_eq!(
            result[Path::new("nested/file.txt")],
            Some(b"contents".to_vec())
        );
        assert_eq!(result[Path::new("nested")], None);
        assert_eq!(result[Path::new("missing.txt")], None);
        assert_eq!(result[Path::new("a-missing.txt")], None);
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(discovered.info().head_name, before_head_name);
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read read-blobs-at-batch references after"),
            before_references
        );
        drop(repository);
    }

    #[test]
    fn read_blobs_at_batch_returns_empty_and_rejects_invalid_commits() {
        let (test_repository, repository) =
            committed_test_repository("read-blobs-at-batch-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        assert!(discovered
            .read_blobs_at_batch(
                repository
                    .head()
                    .required("read HEAD")
                    .target()
                    .required("read HEAD target"),
                &[]
            )
            .required("read an empty blob batch")
            .is_empty());

        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing read-blobs-at-batch object ID");
        let missing_error = discovered
            .read_blobs_at_batch(missing, &[PathBuf::from("file.txt")])
            .required_err("missing read-blobs-at-batch commit must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit read-blobs-at-batch object");
        let non_commit_error = discovered
            .read_blobs_at_batch(blob, &[PathBuf::from("file.txt")])
            .required_err("non-commit read-blobs-at-batch start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn commit_diff_returns_sorted_added_deleted_and_modified_metadata() {
        let (test_repository, repository) = committed_test_repository("commit-diff-metadata");
        commit_file(&repository, "modified.txt", "before");
        commit_file(&repository, "deleted.txt", "deleted");
        let base = repository
            .head()
            .required("read commit-diff base HEAD")
            .target()
            .required("read commit-diff base target");
        fs::write(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("modified.txt"),
            "after",
        )
        .required("write modified test file");
        fs::remove_file(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("deleted.txt"),
        )
        .required("remove deleted test file");
        fs::write(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("added.txt"),
            "added",
        )
        .required("write added test file");
        let mut index = repository.index().required("read commit-diff index");
        index
            .add_path(Path::new("modified.txt"))
            .required("stage modified test file");
        index
            .remove_path(Path::new("deleted.txt"))
            .required("stage deleted test file");
        index
            .add_path(Path::new("added.txt"))
            .required("stage added test file");
        let tree_id = index.write_tree().required("write commit-diff tree");
        index.write().required("write commit-diff index");
        let tree = repository
            .find_tree(tree_id)
            .required("find commit-diff tree");
        let parent = repository
            .find_commit(base)
            .required("find commit-diff parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create commit-diff signature");
        let target = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "commit diff",
                &tree,
                &[&parent],
            )
            .required("create commit-diff target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .diff_commits(base, target)
            .required("diff commit trees");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry
                    .new_path
                    .as_deref()
                    .or(entry.old_path.as_deref())
                    .required("diff entry has a path"))
                .collect::<Vec<_>>(),
            vec!["added.txt", "deleted.txt", "modified.txt"]
        );
        assert_eq!(entries[0].status, git2::Delta::Added);
        assert_eq!(entries[0].old_path, None);
        assert_eq!(entries[0].new_path.as_deref(), Some("added.txt"));
        assert_eq!(entries[0].old_oid, None);
        assert_eq!(
            entries[0].new_oid,
            Some(
                repository
                    .blob(b"added")
                    .required("create expected added blob")
            )
        );
        assert_eq!(entries[1].status, git2::Delta::Deleted);
        assert_eq!(entries[1].old_path.as_deref(), Some("deleted.txt"));
        assert_eq!(entries[1].new_path, None);
        assert_eq!(
            entries[1].old_oid,
            Some(
                repository
                    .blob(b"deleted")
                    .required("create expected deleted blob")
            )
        );
        assert_eq!(entries[1].new_oid, None);
        assert_eq!(entries[2].status, git2::Delta::Modified);
        assert_eq!(entries[2].old_path.as_deref(), Some("modified.txt"));
        assert_eq!(entries[2].new_path.as_deref(), Some("modified.txt"));
        assert_eq!(
            entries[2].old_oid,
            Some(
                repository
                    .blob(b"before")
                    .required("create expected original blob")
            )
        );
        assert_eq!(
            entries[2].new_oid,
            Some(
                repository
                    .blob(b"after")
                    .required("create expected modified blob")
            )
        );
        assert_ne!(entries[2].old_oid, entries[2].new_oid);
        drop(parent);
        drop(tree);
        drop(repository);
    }

    #[test]
    fn commit_diff_rejects_missing_and_non_commit_starts() {
        let (test_repository, repository) = committed_test_repository("commit-diff-invalid");
        let target = repository
            .head()
            .required("read commit-diff target HEAD")
            .target()
            .required("read commit-diff target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing commit-diff object ID");

        let missing_old = discovered
            .diff_commits(missing, target)
            .required_err("missing old commit-diff start must fail");
        assert!(matches!(
            missing_old,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let missing_new = discovered
            .diff_commits(target, missing)
            .required_err("missing new commit-diff start must fail");
        assert!(matches!(
            missing_new,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit commit-diff object");
        let non_commit_old = discovered
            .diff_commits(blob, target)
            .required_err("non-commit old commit-diff start must fail");
        assert!(matches!(
            non_commit_old,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        let non_commit_new = discovered
            .diff_commits(target, blob)
            .required_err("non-commit new commit-diff start must fail");
        assert!(matches!(
            non_commit_new,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn worktree_diff_reports_tracked_and_recursive_untracked_changes_in_order() {
        let (test_repository, repository) = committed_test_repository("worktree-diff");
        commit_file(&repository, "modified.txt", "before");
        commit_file(&repository, "deleted.txt", "deleted");
        let start = repository
            .head()
            .required("read worktree-diff start HEAD")
            .target()
            .required("read worktree-diff start");
        fs::write(test_repository.path().join("modified.txt"), "after")
            .required("modify worktree-diff tracked file");
        fs::remove_file(test_repository.path().join("deleted.txt"))
            .required("delete worktree-diff tracked file");
        let untracked_path = test_repository
            .path()
            .join("untracked")
            .join("nested")
            .join("new.txt");
        fs::create_dir_all(untracked_path.parent().required("find untracked parent"))
            .required("create untracked directory");
        fs::write(&untracked_path, "new").required("write untracked worktree file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .diff_commit_to_worktree(start)
            .required("diff commit to worktree");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry
                    .new_path
                    .as_deref()
                    .or(entry.old_path.as_deref())
                    .required("worktree diff entry has a path"))
                .collect::<Vec<_>>(),
            vec!["deleted.txt", "modified.txt", "untracked/nested/new.txt"]
        );
        assert_eq!(entries[0].status, git2::Delta::Deleted);
        assert_eq!(entries[0].old_path.as_deref(), Some("deleted.txt"));
        assert_eq!(entries[0].new_path, None);
        assert_eq!(
            entries[0].old_oid,
            Some(
                repository
                    .blob(b"deleted")
                    .required("create expected deleted worktree blob")
            )
        );
        assert_eq!(entries[0].new_oid, None);
        assert_eq!(entries[1].status, git2::Delta::Modified);
        assert_eq!(entries[1].old_path.as_deref(), Some("modified.txt"));
        assert_eq!(entries[1].new_path.as_deref(), Some("modified.txt"));
        assert_eq!(
            entries[1].old_oid,
            Some(
                repository
                    .blob(b"before")
                    .required("create expected original worktree blob")
            )
        );
        assert_eq!(entries[1].new_oid, None);
        assert_eq!(entries[2].status, git2::Delta::Untracked);
        assert_eq!(entries[2].old_path, None);
        assert_eq!(
            entries[2].new_path.as_deref(),
            Some("untracked/nested/new.txt")
        );
        assert_eq!(entries[2].old_oid, None);
        assert_eq!(entries[2].new_oid, None);
        drop(repository);
    }

    #[test]
    fn worktree_diff_rejects_missing_and_non_commit_starts() {
        let (test_repository, repository) = committed_test_repository("worktree-diff-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing worktree-diff object ID");

        let missing_error = discovered
            .diff_commit_to_worktree(missing)
            .required_err("missing worktree-diff start must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit worktree-diff object");
        let non_commit_error = discovered
            .diff_commit_to_worktree(blob)
            .required_err("non-commit worktree-diff start must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn worktree_add_detached_creates_a_clean_linked_worktree_at_the_requested_commit() {
        let (test_repository, repository) = committed_test_repository("worktree-add-detached");
        commit_file(&repository, "base.txt", "base");
        commit_file(&repository, "target.txt", "target");
        let target = repository
            .head()
            .required("read worktree-add-detached target HEAD")
            .target()
            .required("worktree-add-detached target HEAD has a target");
        let main_head_name = repository
            .head()
            .required("read worktree-add-detached main HEAD")
            .name()
            .required("worktree-add-detached main HEAD has a name")
            .to_owned();
        let main_index = GitRepository::discover(test_repository.path())
            .required("discover worktree-add-detached main repository")
            .list_index_entries()
            .required("read worktree-add-detached main index");
        let worktree_path = test_repository.path().with_file_name(format!(
            "{}-detached",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_add_detached(&worktree_path, target)
            .required("create detached worktree");

        let linked_repository =
            Repository::open(&worktree_path).required("open linked detached worktree");
        assert!(linked_repository
            .head_detached()
            .required("read linked detached HEAD state"));
        assert_eq!(
            linked_repository
                .head()
                .required("read linked detached HEAD")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(worktree_path.join("base.txt")).required("read linked base file"),
            "base"
        );
        assert_eq!(
            fs::read_to_string(worktree_path.join("target.txt"))
                .required("read linked target file"),
            "target"
        );
        let linked_discovered =
            GitRepository::discover(&worktree_path).required("discover linked worktree");
        assert_eq!(
            linked_discovered
                .list_index_entries()
                .required("read linked worktree index"),
            main_index
        );
        assert!(linked_discovered
            .worktree_status()
            .required("read linked worktree status")
            .is_empty());
        assert_eq!(
            repository
                .head()
                .required("read main HEAD after linked worktree creation")
                .name()
                .required("main HEAD after linked worktree creation has a name"),
            main_head_name
        );
        assert_eq!(
            repository
                .head()
                .required("read main target after linked worktree creation")
                .target(),
            Some(target)
        );
        assert!(discovered
            .worktree_status()
            .required("read main worktree status after linked worktree creation")
            .is_empty());
        drop(linked_discovered);
        drop(linked_repository);
        fs::remove_dir_all(&worktree_path).required("remove linked detached worktree");
        drop(repository);
    }

    #[test]
    fn list_worktrees_includes_main_and_linked_detached_worktrees_in_path_order() {
        let (test_repository, repository) = committed_test_repository("list-worktrees");
        commit_file(&repository, "tracked.txt", "tracked");
        let target = repository
            .head()
            .required("read list-worktrees target HEAD")
            .target()
            .required("list-worktrees target HEAD has a target");
        let main_branch = repository
            .head()
            .required("read list-worktrees main HEAD")
            .name()
            .required("list-worktrees main HEAD has a name")
            .to_owned();
        let before_head = repository
            .head()
            .required("read list-worktrees HEAD before listing")
            .target();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_index = discovered
            .list_index_entries()
            .required("read list-worktrees index before listing");
        let before_status = discovered
            .worktree_status()
            .required("read list-worktrees status before listing");
        let worktree_z = test_repository.path().with_file_name(format!(
            "{}-z",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree_a = test_repository.path().with_file_name(format!(
            "{}-a",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));

        discovered
            .worktree_add_detached(&worktree_z, target)
            .required("create list-worktrees z worktree");
        discovered
            .worktree_add_detached(&worktree_a, target)
            .required("create list-worktrees a worktree");

        let listed: Vec<GitWorktreeInfo> = discovered
            .list_worktrees()
            .required("list main and linked worktrees");
        assert_eq!(listed.len(), 3);
        let listed_paths = listed
            .iter()
            .map(|entry| entry.path.clone())
            .collect::<Vec<_>>();
        let mut sorted_paths = listed_paths.clone();
        sorted_paths.sort();
        assert_eq!(listed_paths, sorted_paths);

        let main_path = repository
            .workdir()
            .required("list-worktrees repository has a worktree")
            .to_path_buf();
        let main = listed
            .iter()
            .find(|entry| entry.path == main_path)
            .required("find list-worktrees main entry");
        assert_eq!(main.head, Some(target));
        assert_eq!(main.branch, Some(main_branch));
        assert!(!main.detached);

        for path in [&worktree_a, &worktree_z] {
            let linked_path = Repository::open(path)
                .required("open list-worktrees linked repository")
                .workdir()
                .required("list-worktrees linked repository has a worktree")
                .to_path_buf();
            let linked = listed
                .iter()
                .find(|entry| entry.path == linked_path)
                .required("find list-worktrees linked entry");
            assert_eq!(linked.head, Some(target));
            assert_eq!(linked.branch, None);
            assert!(linked.detached);
        }

        let linked_discovered = GitRepository::discover(&worktree_a)
            .required("discover linked list-worktrees repository");
        assert_eq!(
            linked_discovered
                .list_worktrees()
                .required("list worktrees from linked repository"),
            listed
        );
        assert_eq!(
            repository
                .head()
                .required("read list-worktrees HEAD after listing")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read list-worktrees index after listing"),
            before_index
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read list-worktrees status after listing"),
            before_status
        );

        drop(linked_discovered);
        drop(discovered);
        drop(repository);
        fs::remove_dir_all(&worktree_a).required("remove list-worktrees a worktree");
        fs::remove_dir_all(&worktree_z).required("remove list-worktrees z worktree");
    }

    #[test]
    fn worktree_add_detached_rejects_invalid_targets_paths_and_destinations_without_mutation() {
        let (test_repository, repository) =
            committed_test_repository("worktree-add-detached-invalid");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read invalid worktree-add-detached target")
            .target()
            .required("invalid worktree-add-detached target has a target");
        let before_head = repository
            .head()
            .required("read invalid worktree-add-detached HEAD")
            .target();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read invalid worktree-add-detached status");
        let before_index = discovered
            .list_index_entries()
            .required("read invalid worktree-add-detached index");
        let invalid_target = repository
            .blob(b"not a commit")
            .required("create invalid worktree-add-detached target");
        let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing worktree-add-detached target");
        let missing_path = test_repository.path().join("missing-detached");

        let invalid_error = discovered
            .worktree_add_detached(&missing_path, invalid_target)
            .required_err("non-commit worktree-add-detached target must fail");
        assert!(matches!(
            invalid_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert!(!missing_path.exists());
        let missing_error = discovered
            .worktree_add_detached(&missing_path, missing_target)
            .required_err("missing worktree-add-detached target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(!missing_path.exists());

        let existing_error = discovered
            .worktree_add_detached(test_repository.path(), target)
            .required_err("existing worktree-add-detached destination must fail");
        assert!(matches!(
            existing_error,
            GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
        ));
        let invalid_path_error = discovered
            .worktree_add_detached(PathBuf::new(), target)
            .required_err("empty worktree-add-detached path must fail");
        assert!(matches!(
            invalid_path_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidWorktreePath"
        ));

        assert_eq!(
            repository
                .head()
                .required("read HEAD after invalid worktree-add-detached requests")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after invalid worktree-add-detached requests"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read index after invalid worktree-add-detached requests"),
            before_index
        );
        drop(repository);
    }

    #[test]
    fn worktree_add_no_checkout_creates_an_unpopulated_detached_worktree() {
        let (test_repository, repository) = committed_test_repository("worktree-add-no-checkout");
        commit_file(&repository, "base.txt", "base");
        commit_file(&repository, "target.txt", "target");
        let target = repository
            .head()
            .required("read worktree-add-no-checkout target HEAD")
            .target()
            .required("worktree-add-no-checkout target HEAD has a target");
        let main_head_name = repository
            .head()
            .required("read worktree-add-no-checkout main HEAD")
            .name()
            .required("worktree-add-no-checkout main HEAD has a name")
            .to_owned();
        let main_head_target = repository
            .find_reference(&main_head_name)
            .required("read worktree-add-no-checkout main reference")
            .target();
        let main_index = GitRepository::discover(test_repository.path())
            .required("discover worktree-add-no-checkout main repository")
            .list_index_entries()
            .required("read worktree-add-no-checkout main index");
        let worktree_path = test_repository.path().with_file_name(format!(
            "{}-no-checkout",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_add_no_checkout(&worktree_path, target)
            .required("create no-checkout worktree");

        let linked_repository =
            Repository::open(&worktree_path).required("open linked no-checkout worktree");
        assert!(linked_repository
            .head_detached()
            .required("read linked no-checkout detached HEAD state"));
        assert_eq!(
            linked_repository
                .head()
                .required("read linked no-checkout HEAD")
                .target(),
            Some(target)
        );
        assert!(!worktree_path.join("base.txt").exists());
        assert!(!worktree_path.join("target.txt").exists());
        assert_eq!(
            repository
                .head()
                .required("read main HEAD after no-checkout worktree creation")
                .name()
                .required("main HEAD after no-checkout worktree creation has a name"),
            main_head_name
        );
        assert_eq!(
            repository
                .find_reference(&main_head_name)
                .required("read main reference after no-checkout worktree creation")
                .target(),
            main_head_target
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read main index after no-checkout worktree creation"),
            main_index
        );
        drop(linked_repository);
        fs::remove_dir_all(&worktree_path).required("remove linked no-checkout worktree");
        drop(repository);
    }

    #[test]
    fn worktree_add_no_checkout_rejects_invalid_targets_without_mutation() {
        let (test_repository, repository) =
            committed_test_repository("worktree-add-no-checkout-invalid");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read invalid worktree-add-no-checkout target")
            .target()
            .required("invalid worktree-add-no-checkout target has a target");
        let before_head = repository
            .head()
            .required("read invalid worktree-add-no-checkout HEAD")
            .target();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read invalid worktree-add-no-checkout status");
        let before_index = discovered
            .list_index_entries()
            .required("read invalid worktree-add-no-checkout index");
        let invalid_target = repository
            .blob(b"not a commit")
            .required("create invalid worktree-add-no-checkout target");
        let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing worktree-add-no-checkout target");
        let missing_path = test_repository.path().join("missing-no-checkout");

        let invalid_error = discovered
            .worktree_add_no_checkout(&missing_path, invalid_target)
            .required_err("non-commit no-checkout target must fail");
        assert!(matches!(
            invalid_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert!(!missing_path.exists());
        let missing_error = discovered
            .worktree_add_no_checkout(&missing_path, missing_target)
            .required_err("missing no-checkout target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(!missing_path.exists());

        let existing_error = discovered
            .worktree_add_no_checkout(test_repository.path(), target)
            .required_err("existing no-checkout destination must fail");
        assert!(matches!(
            existing_error,
            GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
        ));
        let invalid_path_error = discovered
            .worktree_add_no_checkout(PathBuf::new(), target)
            .required_err("empty no-checkout worktree path must fail");
        assert!(matches!(
            invalid_path_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidWorktreePath"
        ));

        assert_eq!(
            repository
                .head()
                .required("read HEAD after invalid no-checkout requests")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after invalid no-checkout requests"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read index after invalid no-checkout requests"),
            before_index
        );
        drop(repository);
    }

    #[test]
    fn native_read_surface_preserves_repository_state() {
        let (test_repository, repository) = committed_test_repository("native-read-surface-state");
        let base = repository
            .head()
            .required("read native read-surface base HEAD")
            .target()
            .required("read native read-surface base target");
        let payload = "native read surface";
        commit_file(&repository, "tracked.txt", payload);
        let head = repository
            .head()
            .required("read native read-surface HEAD")
            .target()
            .required("read native read-surface target");
        let tracked_blob = repository
            .find_commit(head)
            .required("find native read-surface commit")
            .tree()
            .required("read native read-surface tree")
            .get_path(Path::new("tracked.txt"))
            .required("find native read-surface tracked blob")
            .id();
        let expected_head = head.to_string();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before = repository_snapshot(&repository);
        let paths = vec![PathBuf::from("tracked.txt")];

        assert_eq!(
            discovered.info().head.as_deref(),
            Some(expected_head.as_str())
        );
        assert!(!discovered.info().detached);
        discovered
            .list_references("refs/")
            .required("list native read-surface references");
        discovered
            .list_tree(head)
            .required("list native read-surface tree");
        let tree_entry = discovered
            .tree_path(head, Path::new("tracked.txt"))
            .required("look up native read-surface tree path")
            .required("native read-surface tree path exists");
        assert_eq!(tree_entry.oid, tracked_blob);
        discovered
            .lookup_tree_entries_at_batch(head, &paths)
            .required("look up native read-surface tree paths");
        assert_eq!(
            discovered
                .lookup_blob_at(head, Path::new("tracked.txt"))
                .required("look up native read-surface blob"),
            Some(tracked_blob)
        );
        discovered
            .lookup_blobs_at_batch(head, &paths)
            .required("look up native read-surface blobs");
        assert_eq!(
            discovered
                .read_blobs_at_batch(head, &paths)
                .required("read native read-surface blobs")[Path::new("tracked.txt")]
            .as_deref(),
            Some(payload.as_bytes())
        );
        assert_eq!(
            discovered
                .read_blob(tracked_blob)
                .required("read native read-surface blob"),
            payload.as_bytes()
        );
        let mut chunks = Vec::new();
        discovered
            .visit_blob_chunks(tracked_blob, 4, |chunk| chunks.extend_from_slice(chunk))
            .required("visit native read-surface blob chunks");
        assert_eq!(chunks, payload.as_bytes());
        assert_eq!(
            discovered
                .object_kind(tracked_blob)
                .required("read native read-surface object kind"),
            git2::ObjectType::Blob
        );
        discovered
            .object_sizes(&[tracked_blob, head])
            .required("read native read-surface object sizes");
        discovered
            .list_objects(base, head)
            .required("list native read-surface reachable objects");
        discovered
            .read_blobs(&[tracked_blob])
            .required("read native read-surface blob batch");

        assert_eq!(repository_snapshot(&repository), before);
        drop(repository);
    }

    #[test]
    fn object_blob_read_return_complete_native_object_data() {
        let (test_repository, repository) = committed_test_repository("object-blob-read");
        let payload = (0..(32 * 1024 + 17))
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let blob = repository
            .blob(&payload)
            .required("create large blob object");
        let commit = repository
            .head()
            .required("read object-blob test HEAD")
            .target()
            .required("read object-blob test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .object_kind(blob)
                .required("look up blob object kind"),
            git2::ObjectType::Blob
        );
        assert_eq!(
            discovered
                .object_kind(commit)
                .required("look up commit object kind"),
            git2::ObjectType::Commit
        );
        assert_eq!(
            discovered
                .read_blob(blob)
                .required("read complete blob object"),
            payload
        );
        drop(repository);
    }

    #[test]
    fn large_repository_native_tree_diff_and_blob_visit_exceed_measured_repo() {
        // Measured on 2026-09-30: this repository had 1,515 tracked files and
        // its largest tracked file was 558,056 bytes. These workloads exceed
        // both observed sizes. They are proof fixtures, not product limits.
        const FILE_COUNT: usize = 2_048;
        const BLOB_BYTES: usize = 2 * 1024 * 1024;
        const CHUNK_BYTES: usize = 558_056;

        let test_repository = TestRepository::new("large-repository-native");
        let repository =
            Repository::init(test_repository.path()).required("initialize large repository");
        commit(&repository);
        let parent = repository
            .head()
            .required("read large repository parent")
            .peel_to_commit()
            .required("resolve large repository parent");
        let shared_blob = repository
            .blob(b"native large-repository fixture\n")
            .required("create shared large-repository blob");
        let large_payload = (0..BLOB_BYTES)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let large_blob = repository
            .blob(&large_payload)
            .required("create measured large blob");
        let mut tree_builder = repository
            .treebuilder(None)
            .required("create large repository tree");
        for index in 0..FILE_COUNT {
            tree_builder
                .insert(format!("entry-{index:04}.txt"), shared_blob, 0o100644)
                .required("insert large repository tree entry");
        }
        tree_builder
            .insert("large.bin", large_blob, 0o100644)
            .required("insert measured large blob");
        let tree_id = tree_builder.write().required("write large repository tree");
        drop(tree_builder);
        let tree = repository
            .find_tree(tree_id)
            .required("read large repository tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create large repository signature");
        let head = repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "large repository",
                &tree,
                &[&parent],
            )
            .required("commit large repository tree");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let mut expected_paths = (0..FILE_COUNT)
            .map(|index| format!("entry-{index:04}.txt"))
            .chain(["large.bin".to_owned()])
            .collect::<Vec<_>>();
        expected_paths.sort();
        let tree_paths = discovered
            .list_tree(head)
            .required("list large repository tree")
            .into_iter()
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        assert_eq!(tree_paths, expected_paths);
        let diff_paths = discovered
            .diff_commits(parent.id(), head)
            .required("diff large repository commits")
            .into_iter()
            .map(|entry| entry.new_path.required("read added large repository path"))
            .collect::<Vec<_>>();
        assert_eq!(diff_paths, expected_paths);
        let mut visited = 0;
        let mut chunks = 0;
        let mut digest = Sha256::new();
        discovered
            .visit_blob_chunks(large_blob, CHUNK_BYTES, |chunk| {
                visited += chunk.len();
                chunks += 1;
                digest.update(chunk);
            })
            .required("visit measured large blob");
        assert_eq!(visited, BLOB_BYTES);
        assert!(chunks > 1);
        assert_eq!(digest.finalize(), Sha256::digest(&large_payload));
        drop(tree);
        drop(parent);
        drop(repository);
    }

    #[test]
    fn object_blob_read_reject_missing_and_non_blob_objects() {
        let (test_repository, repository) = committed_test_repository("object-blob-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object ID");
        let commit = repository
            .head()
            .required("read object-blob invalidation HEAD")
            .target()
            .required("read object-blob invalidation HEAD target");

        let missing_kind = discovered
            .object_kind(missing)
            .required_err("missing object kind must fail");
        assert!(matches!(
            missing_kind,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let missing_blob = discovered
            .read_blob(missing)
            .required_err("missing blob must fail");
        assert!(matches!(
            missing_blob,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let non_blob = discovered
            .read_blob(commit)
            .required_err("non-blob object must fail");
        assert!(matches!(
            non_blob,
            GitRepositoryError::Reference(details) if details.code == "InvalidBlob"
        ));
        drop(repository);
    }

    #[test]
    fn visit_blob_chunks_handles_empty_and_exact_size_blobs_without_mutation() {
        let (test_repository, repository) = committed_test_repository("visit-blob-chunks-basic");
        let empty_blob = repository.blob(&[]).required("create empty blob");
        let exact_payload = b"exact-size";
        let exact_blob = repository
            .blob(exact_payload)
            .required("create exact-size blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = repository
            .head()
            .required("read visit-blob-chunks HEAD before")
            .target();
        let before_head_name = repository
            .head()
            .required("read visit-blob-chunks HEAD name before")
            .name()
            .required("read visit-blob-chunks HEAD name")
            .to_owned();
        let before_references = discovered
            .list_references("refs/")
            .required("read visit-blob-chunks references before");
        let before_status = discovered
            .worktree_status()
            .required("read visit-blob-chunks status before");
        let before_index = discovered
            .list_index_entries()
            .required("read visit-blob-chunks index before");

        let mut empty_chunks = Vec::new();
        discovered
            .visit_blob_chunks(empty_blob, 4, |chunk| empty_chunks.push(chunk.to_vec()))
            .required("visit empty blob chunks");
        assert!(empty_chunks.is_empty());

        let mut exact_chunks = Vec::new();
        discovered
            .visit_blob_chunks(exact_blob, exact_payload.len(), |chunk| {
                exact_chunks.push(chunk.to_vec())
            })
            .required("visit exact-size blob chunks");
        assert_eq!(exact_chunks, vec![exact_payload.to_vec()]);
        assert_eq!(
            exact_chunks.iter().flatten().copied().collect::<Vec<_>>(),
            exact_payload
        );

        assert_eq!(
            repository
                .head()
                .required("read visit-blob-chunks HEAD after")
                .target(),
            before_head
        );
        assert_eq!(
            repository
                .head()
                .required("read visit-blob-chunks HEAD name after")
                .name()
                .required("read visit-blob-chunks HEAD name after"),
            before_head_name
        );
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read visit-blob-chunks references after"),
            before_references
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read visit-blob-chunks status after"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read visit-blob-chunks index after"),
            before_index
        );
        drop(repository);
    }

    #[test]
    fn visit_blob_chunks_preserves_boundaries_for_smaller_and_larger_sizes() {
        let (test_repository, repository) =
            committed_test_repository("visit-blob-chunks-boundaries");
        let payload = b"abcdefghij";
        let blob = repository
            .blob(payload)
            .required("create chunk-boundary blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let mut smaller_chunks = Vec::new();
        discovered
            .visit_blob_chunks(blob, 3, |chunk| smaller_chunks.push(chunk.to_vec()))
            .required("visit smaller blob chunks");
        assert_eq!(
            smaller_chunks,
            vec![
                b"abc".to_vec(),
                b"def".to_vec(),
                b"ghi".to_vec(),
                b"j".to_vec()
            ]
        );
        assert_eq!(
            smaller_chunks.iter().flatten().copied().collect::<Vec<_>>(),
            payload
        );

        let mut larger_chunks = Vec::new();
        discovered
            .visit_blob_chunks(blob, payload.len() + 1, |chunk| {
                larger_chunks.push(chunk.to_vec())
            })
            .required("visit larger blob chunks");
        assert_eq!(larger_chunks, vec![payload.to_vec()]);
        drop(repository);
    }

    #[test]
    fn visit_blob_chunks_rejects_zero_size_and_missing_blobs() {
        let (test_repository, repository) = committed_test_repository("visit-blob-chunks-invalid");
        let blob = repository
            .blob(b"chunk-size validation")
            .required("create chunk-size validation blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing blob ID");

        let zero_size = discovered
            .visit_blob_chunks(blob, 0, |_| {})
            .required_err("zero chunk size must fail");
        assert!(matches!(
            zero_size,
            GitRepositoryError::InvalidInput(details) if details.code == "InvalidChunkSize"
        ));

        let missing_blob = discovered
            .visit_blob_chunks(missing, 4, |_| {})
            .required_err("missing blob must fail");
        assert!(matches!(
            missing_blob,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn read_blobs_returns_deduplicated_blob_results_without_reference_mutation() {
        let (test_repository, repository) = committed_test_repository("read-blobs");
        let first_payload = b"first blob";
        let second_payload = b"second blob";
        let first_blob = repository
            .blob(first_payload)
            .required("create first read-blobs blob");
        let second_blob = repository
            .blob(second_payload)
            .required("create second read-blobs blob");
        let before_head = repository
            .head()
            .required("read read-blobs HEAD before batch")
            .target();
        let before_head_name = repository
            .head()
            .required("read read-blobs HEAD name before batch")
            .name()
            .required("read read-blobs HEAD name")
            .to_owned();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_references = discovered
            .list_references("refs/")
            .required("read read-blobs references before batch");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing read-blobs object ID");
        let commit = before_head.required("read read-blobs commit target");

        assert!(discovered
            .read_blobs(&[])
            .required("read empty blob batch")
            .is_empty());

        let blobs = discovered
            .read_blobs(&[second_blob, missing, first_blob, commit, first_blob])
            .required("read blob batch");
        assert_eq!(blobs.len(), 4);
        assert_eq!(blobs.get(&first_blob), Some(&Some(first_payload.to_vec())));
        assert_eq!(
            blobs.get(&second_blob),
            Some(&Some(second_payload.to_vec()))
        );
        assert_eq!(blobs.get(&missing), Some(&None));
        assert_eq!(blobs.get(&commit), Some(&None));

        assert_eq!(
            repository
                .head()
                .required("read read-blobs HEAD after batch")
                .target(),
            before_head
        );
        assert_eq!(
            repository
                .head()
                .required("read read-blobs HEAD name after batch")
                .name()
                .required("read read-blobs HEAD name after batch"),
            before_head_name
        );
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("read read-blobs references after batch"),
            before_references
        );
        drop(repository);
    }

    #[test]
    fn object_sizes_returns_sorted_unique_payload_lengths_and_omits_missing_objects() {
        let (test_repository, repository) = committed_test_repository("object-sizes");
        let payload = b"object size payload";
        let blob = repository.blob(payload).required("create object-size blob");
        let commit = repository
            .head()
            .required("read object-size test HEAD")
            .target()
            .required("read object-size test HEAD target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object-size ID");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .object_sizes(&[])
            .required("look up empty object-size input")
            .is_empty());

        let sizes = discovered
            .object_sizes(&[commit, blob, commit, missing, blob])
            .required("look up object sizes");
        let commit_size = repository
            .odb()
            .required("read object-size test object database")
            .read(commit)
            .required("read commit object")
            .data()
            .len();
        let mut expected_keys = [blob, commit];
        expected_keys.sort_unstable();
        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes.get(&blob), Some(&payload.len()));
        assert_eq!(sizes.get(&commit), Some(&commit_size));
        assert_eq!(sizes.keys().copied().collect::<Vec<_>>(), expected_keys);
        drop(repository);
    }

    #[test]
    fn object_listing_returns_base_excluded_unique_objects_with_blob_paths() {
        let (test_repository, repository) = committed_test_repository("object-listing");
        commit_file(&repository, "base.txt", "base");
        let base = repository
            .head()
            .required("read object-listing base HEAD")
            .target()
            .required("read object-listing base HEAD target");
        fs::create_dir_all(
            repository
                .workdir()
                .required("object-listing test repository has a worktree")
                .join("nested"),
        )
        .required("create object-listing nested directory");
        commit_file(&repository, "nested/z.txt", "head blob");
        let first_head = repository
            .head()
            .required("read first object-listing head")
            .target()
            .required("read first object-listing head target");
        commit_file(&repository, "nested/a.txt", "head blob");
        let head = repository
            .head()
            .required("read final object-listing head")
            .target()
            .required("read final object-listing head target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let first_tree = repository
            .find_commit(first_head)
            .required("find first object-listing head commit")
            .tree()
            .required("read first object-listing head tree");
        let final_tree = repository
            .find_commit(head)
            .required("find final object-listing head commit")
            .tree()
            .required("read final object-listing head tree");
        let new_blob = final_tree
            .get_path(Path::new("nested/a.txt"))
            .required("find object-listing blob")
            .id();
        let mut expected_oids = vec![
            first_head,
            head,
            first_tree.id(),
            final_tree.id(),
            first_tree
                .get_path(Path::new("nested"))
                .required("find first object-listing nested tree")
                .id(),
            final_tree
                .get_path(Path::new("nested"))
                .required("find final object-listing nested tree")
                .id(),
            new_blob,
        ];
        expected_oids.sort_unstable();

        let objects = discovered
            .list_objects(base, head)
            .required("list object-listing range");
        assert_eq!(
            objects.iter().map(|object| object.oid).collect::<Vec<_>>(),
            expected_oids
        );
        assert_eq!(
            objects
                .iter()
                .filter_map(|object| (object.oid == new_blob).then_some(object.path.as_deref()))
                .collect::<Vec<_>>(),
            vec![Some("nested/a.txt")]
        );
        assert_eq!(
            objects,
            discovered
                .list_objects(base, head)
                .required("repeat object-listing range")
        );
        drop(first_tree);
        drop(final_tree);
        drop(repository);
    }

    #[test]
    fn object_listing_rejects_missing_and_non_commit_starts() {
        let (test_repository, repository) = committed_test_repository("object-listing-invalid");
        let head = repository
            .head()
            .required("read invalid object-listing HEAD")
            .target()
            .required("read invalid object-listing HEAD target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing object-listing ID");
        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit object-listing object");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_base = discovered
            .list_objects(missing, head)
            .required_err("missing object-listing base must fail");
        assert!(matches!(
            missing_base,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let missing_head = discovered
            .list_objects(head, missing)
            .required_err("missing object-listing head must fail");
        assert!(matches!(
            missing_head,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let non_commit_base = discovered
            .list_objects(blob, head)
            .required_err("non-commit object-listing base must fail");
        assert!(matches!(
            non_commit_base,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        let non_commit_head = discovered
            .list_objects(head, blob)
            .required_err("non-commit object-listing head must fail");
        assert!(matches!(
            non_commit_head,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        drop(repository);
    }

    #[test]
    fn lists_and_resolves_sorted_references_without_mutating_repository() {
        let (test_repository, repository) = committed_test_repository("references");
        let head = repository.head().required("read test HEAD");
        let oid = head.target().required("read test HEAD target");
        let base_name = head.name().required("read test HEAD name").to_owned();
        drop(head);
        repository
            .reference(
                "refs/heads/z-branch",
                oid,
                false,
                "create test branch reference",
            )
            .required("create test branch reference");
        repository
            .reference_symbolic(
                "refs/heads/alias",
                &base_name,
                false,
                "create test symbolic reference",
            )
            .required("create test symbolic reference");
        repository
            .reference("refs/tags/a-tag", oid, false, "create test tag reference")
            .required("create test tag reference");

        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = discovered.info().head.clone();
        let heads = discovered
            .list_references("refs/heads/")
            .required("list branch references");
        assert_eq!(
            heads
                .iter()
                .map(|reference| reference.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "refs/heads/alias",
                base_name.as_str(),
                "refs/heads/z-branch",
            ]
        );
        let tags = discovered
            .list_references("refs/tags/")
            .required("list tag references");
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "refs/tags/a-tag");
        assert_eq!(tags[0].target, Some(oid));
        assert_eq!(tags[0].symbolic_target, None);

        let symbolic = discovered
            .resolve_reference("refs/heads/alias")
            .required("resolve symbolic reference");
        assert_eq!(symbolic.name, "refs/heads/alias");
        assert_eq!(symbolic.target, None);
        assert_eq!(
            symbolic.symbolic_target.as_deref(),
            Some(base_name.as_str())
        );

        let direct = discovered
            .resolve_reference("refs/tags/a-tag")
            .required("resolve direct reference");
        assert_eq!(direct.target, Some(oid));
        assert_eq!(direct.symbolic_target, None);
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(
            discovered
                .list_references("refs/tags/")
                .required("repeat tag reference listing"),
            tags
        );
        drop(repository);
    }

    #[test]
    fn tag_list_returns_all_tags_and_git_glob_matches_in_stable_order() {
        let (test_repository, repository) = committed_test_repository("tag-list");
        let target = repository
            .head()
            .required("read test HEAD")
            .target()
            .required("read test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_lightweight_tag("z-release", Some(target))
            .required("create z release tag");
        discovered
            .create_lightweight_tag("a-release", Some(target))
            .required("create a release tag");
        discovered
            .create_annotated_tag(
                "v1.0.0",
                Some(target),
                &TagSignature {
                    name: "Soda Test".to_owned(),
                    email: "soda-test@example.invalid".to_owned(),
                    timestamp_seconds: 0,
                    offset_minutes: 0,
                },
                "release v1.0.0",
            )
            .required("create annotated release tag");

        assert_eq!(
            discovered.list_tags(None).required("list all tags"),
            vec!["a-release", "v1.0.0", "z-release"]
        );
        assert_eq!(
            discovered
                .list_tags(Some("v1.0.0"))
                .required("list exact tag match"),
            vec!["v1.0.0"]
        );
        assert_eq!(
            discovered
                .list_tags(Some("*-release"))
                .required("list wildcard tag matches"),
            vec!["a-release", "z-release"]
        );
        assert!(discovered
            .list_tags(Some("missing*"))
            .required("list tags with no matches")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn rejects_empty_reference_inputs_and_reports_missing_references() {
        let (test_repository, repository) = committed_test_repository("reference-errors");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let empty_prefix = discovered
            .list_references("")
            .required_err("empty reference prefix must fail");
        assert!(matches!(
            empty_prefix,
            GitRepositoryError::Reference(details) if details.code == "EmptyReferencePrefix"
        ));
        let empty_name = discovered
            .resolve_reference("")
            .required_err("empty reference name must fail");
        assert!(matches!(
            empty_name,
            GitRepositoryError::Reference(details) if details.code == "EmptyReferenceName"
        ));
        let missing = discovered
            .resolve_reference("refs/heads/missing")
            .required_err("missing reference must fail");
        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn reference_cas_validates_and_updates_atomically() {
        let (test_repository, repository) = committed_test_repository("reference-cas");
        let first_target = repository
            .head()
            .required("read first test HEAD")
            .target()
            .required("read first test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second test HEAD")
            .target()
            .required("read second test HEAD target");
        let non_commit_target = repository
            .blob(b"not a commit")
            .required("create non-commit target");
        repository
            .reference(
                "refs/heads/cas",
                first_target,
                false,
                "create CAS test reference",
            )
            .required("create CAS test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference_cas("refs/heads/cas", second_target, Some(first_target))
            .required("update expected existing reference");
        assert_eq!(updated.target, Some(second_target));

        let created = discovered
            .update_reference_cas("refs/heads/new-cas", first_target, None)
            .required("create expected-absent reference");
        assert_eq!(created.target, Some(first_target));

        let stale = discovered
            .update_reference_cas("refs/heads/cas", first_target, Some(first_target))
            .required_err("stale expectation must fail");
        assert!(matches!(
            stale,
            GitRepositoryError::Reference(details) if details.code == "StaleReference"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/cas")
                .required("resolve unchanged stale reference")
                .target,
            Some(second_target)
        );

        let invalid_target = discovered
            .update_reference_cas("refs/heads/cas", non_commit_target, Some(second_target))
            .required_err("non-commit target must fail");
        assert!(matches!(
            invalid_target,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/cas")
                .required("resolve unchanged invalid-target reference")
                .target,
            Some(second_target)
        );

        let invalid_name = discovered
            .update_reference_cas("refs/heads/bad name", second_target, None)
            .required_err("invalid reference name must fail");
        assert!(matches!(
            invalid_name,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
        ));
        let invalid_lookup = discovered.resolve_reference("refs/heads/bad name");
        assert!(matches!(
            invalid_lookup,
            Err(GitRepositoryError::Reference(details)) if details.code == "InvalidSpec"
        ));
        drop(repository);
    }

    #[test]
    fn update_reference_replaces_direct_reference_and_preserves_unrelated_refs() {
        let (test_repository, repository) = committed_test_repository("update-reference-direct");
        let first_target = repository
            .head()
            .required("read first update-reference test HEAD")
            .target()
            .required("read first update-reference test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second update-reference test HEAD")
            .target()
            .required("read second update-reference test HEAD target");
        repository
            .reference(
                "refs/soda/update-direct",
                first_target,
                false,
                "create direct update-reference test reference",
            )
            .required("create direct update-reference test reference");
        repository
            .reference(
                "refs/soda/update-unrelated",
                first_target,
                false,
                "create unrelated update-reference test reference",
            )
            .required("create unrelated update-reference test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference("refs/soda/update-direct", second_target)
            .required("replace direct reference");

        assert_eq!(updated.name, "refs/soda/update-direct");
        assert_eq!(updated.target, Some(second_target));
        assert_eq!(updated.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/update-direct")
                .required("resolve replaced direct reference")
                .target,
            Some(second_target)
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/update-unrelated")
                .required("resolve unrelated reference")
                .target,
            Some(first_target)
        );
        drop(repository);
    }

    #[test]
    fn update_reference_moves_symbolic_head_without_detaching() {
        let (test_repository, repository) = committed_test_repository("update-reference-head");
        let first_target = repository
            .head()
            .required("read first symbolic-head test HEAD")
            .target()
            .required("read first symbolic-head test HEAD target");
        let branch_name = repository
            .find_reference("HEAD")
            .required("read symbolic-head test branch")
            .symbolic_target()
            .required("read symbolic-head test branch name")
            .required("symbolic-head test branch name is present")
            .to_owned();
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read moved symbolic-head test HEAD")
            .target()
            .required("read moved symbolic-head test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference("HEAD", first_target)
            .required("move symbolic HEAD without detaching");

        assert_eq!(updated.name, branch_name);
        assert_eq!(updated.target, Some(first_target));
        assert_eq!(updated.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference(&branch_name)
                .required("resolve moved symbolic-head branch")
                .target,
            Some(first_target)
        );
        let head = repository
            .find_reference("HEAD")
            .required("read symbolic HEAD after update");
        assert_eq!(head.target(), None);
        assert_eq!(
            head.symbolic_target()
                .required("read symbolic HEAD target after update"),
            Some(branch_name.as_str())
        );
        assert_ne!(first_target, second_target);
        drop(head);
        drop(repository);
    }

    #[test]
    fn update_reference_creates_an_absent_direct_reference() {
        let (test_repository, repository) = committed_test_repository("update-reference-create");
        let target = repository
            .head()
            .required("read absent-reference test HEAD")
            .target()
            .required("read absent-reference test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference("refs/soda/created", target)
            .required("create absent direct reference");

        assert_eq!(updated.name, "refs/soda/created");
        assert_eq!(updated.target, Some(target));
        assert_eq!(updated.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/created")
                .required("resolve created direct reference"),
            updated
        );
        drop(repository);
    }

    #[test]
    fn update_reference_rejects_invalid_names_and_targets() {
        let (test_repository, repository) = committed_test_repository("update-reference-errors");
        let target = repository
            .head()
            .required("read invalid-input test HEAD")
            .target()
            .required("read invalid-input test HEAD target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing update-reference target");
        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit update-reference target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for name in ["", "refs/soda/update-bad name"] {
            let error = discovered
                .update_reference(name, target)
                .required_err("invalid reference name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
            ));
        }
        let missing_error = discovered
            .update_reference("refs/soda/update-missing", missing)
            .required_err("missing reference target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let non_commit_error = discovered
            .update_reference("refs/soda/update-non-commit", blob)
            .required_err("non-commit reference target must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
        ));
        drop(repository);
    }

    #[test]
    fn update_reference_no_deref_replaces_direct_reference_and_preserves_unrelated_refs() {
        let (test_repository, repository) =
            committed_test_repository("update-reference-no-deref-direct");
        let first_target = repository
            .head()
            .required("read first update-reference test HEAD")
            .target()
            .required("read first update-reference test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second update-reference test HEAD")
            .target()
            .required("read second update-reference test HEAD target");
        repository
            .reference(
                "refs/soda/no-deref-direct",
                first_target,
                false,
                "create direct no-deref test reference",
            )
            .required("create direct no-deref test reference");
        repository
            .reference(
                "refs/soda/no-deref-unrelated",
                first_target,
                false,
                "create unrelated no-deref test reference",
            )
            .required("create unrelated no-deref test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference_no_deref("refs/soda/no-deref-direct", second_target, None)
            .required("replace direct reference without dereferencing");

        assert_eq!(updated.name, "refs/soda/no-deref-direct");
        assert_eq!(updated.target, Some(second_target));
        assert_eq!(updated.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/no-deref-direct")
                .required("resolve replaced direct reference")
                .target,
            Some(second_target)
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/no-deref-unrelated")
                .required("resolve unrelated reference")
                .target,
            Some(first_target)
        );
        drop(repository);
    }

    #[test]
    fn update_reference_no_deref_replaces_symbolic_head_without_moving_branch_target() {
        let (test_repository, repository) =
            committed_test_repository("update-reference-no-deref-head");
        let first_target = repository
            .head()
            .required("read first symbolic-head test HEAD")
            .target()
            .required("read first symbolic-head test HEAD target");
        let branch_name = repository
            .find_reference("HEAD")
            .required("read symbolic-head test branch")
            .symbolic_target()
            .required("read symbolic-head test branch name")
            .required("symbolic-head test branch name is present")
            .to_owned();
        commit_file(&repository, "tracked.txt", "second");
        let branch_target = repository
            .head()
            .required("read moved symbolic-head test HEAD")
            .target()
            .required("read moved symbolic-head test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .update_reference_no_deref("HEAD", first_target, None)
            .required("replace symbolic HEAD without dereferencing");

        assert_eq!(updated.name, "HEAD");
        assert_eq!(updated.target, Some(first_target));
        assert_eq!(updated.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference(&branch_name)
                .required("resolve unchanged symbolic-head branch")
                .target,
            Some(branch_target)
        );
        let head = repository
            .find_reference("HEAD")
            .required("read replaced symbolic HEAD");
        assert_eq!(head.target(), Some(first_target));
        assert_eq!(
            head.symbolic_target()
                .required("read replaced symbolic HEAD target"),
            None
        );
        drop(head);
        drop(repository);
    }

    #[test]
    fn update_reference_no_deref_honors_expected_old_and_rejects_stale_updates() {
        let (test_repository, repository) =
            committed_test_repository("update-reference-no-deref-cas");
        let first_target = repository
            .head()
            .required("read first no-deref CAS test HEAD")
            .target()
            .required("read first no-deref CAS test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second no-deref CAS test HEAD")
            .target()
            .required("read second no-deref CAS test HEAD target");
        repository
            .reference(
                "refs/soda/no-deref-cas",
                first_target,
                false,
                "create no-deref CAS test reference",
            )
            .required("create no-deref CAS test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .update_reference_no_deref("refs/soda/no-deref-cas", second_target, Some(first_target))
            .required("update no-deref reference with expected old target");
        let stale = discovered
            .update_reference_no_deref("refs/soda/no-deref-cas", first_target, Some(first_target))
            .required_err("stale no-deref update must fail");
        assert!(matches!(
            stale,
            GitRepositoryError::Reference(details) if details.code == "StaleReference"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/no-deref-cas")
                .required("resolve unchanged stale no-deref reference")
                .target,
            Some(second_target)
        );
        drop(repository);
    }

    #[test]
    fn update_reference_no_deref_rejects_missing_non_commit_and_invalid_targets() {
        let (test_repository, repository) =
            committed_test_repository("update-reference-no-deref-errors");
        let target = repository
            .head()
            .required("read no-deref error test HEAD")
            .target()
            .required("read no-deref error test HEAD target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing no-deref target");
        let blob = repository
            .blob(b"not a commit")
            .required("create non-commit no-deref target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing_error = discovered
            .update_reference_no_deref("refs/soda/no-deref-missing", missing, None)
            .required_err("missing no-deref target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        let non_commit_error = discovered
            .update_reference_no_deref("refs/soda/no-deref-non-commit", blob, None)
            .required_err("non-commit no-deref target must fail");
        assert!(matches!(
            non_commit_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidReferenceTarget"
        ));
        for name in ["", "refs/soda/no-deref-bad name"] {
            let invalid_name = discovered
                .update_reference_no_deref(name, target, None)
                .required_err("invalid no-deref reference name must fail");
            assert!(matches!(
                invalid_name,
                GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
            ));
        }
        drop(repository);
    }

    #[test]
    fn reference_deletion_removes_an_arbitrary_direct_reference_and_reports_missing() {
        let (test_repository, repository) = committed_test_repository("reference-deletion");
        let target = repository
            .head()
            .required("read reference-deletion test HEAD")
            .target()
            .required("read reference-deletion test HEAD target");
        repository
            .reference(
                "refs/soda/arbitrary",
                target,
                false,
                "create arbitrary reference",
            )
            .required("create arbitrary reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .delete_reference("refs/soda/arbitrary", None)
            .required("delete arbitrary reference");
        let missing = discovered
            .delete_reference("refs/soda/arbitrary", None)
            .required_err("deleting a missing arbitrary reference must fail");

        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(matches!(
            discovered.resolve_reference("refs/soda/arbitrary"),
            Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn reference_deletion_honors_a_matching_expected_old_target() {
        let (test_repository, repository) = committed_test_repository("reference-deletion-cas");
        let target = repository
            .head()
            .required("read reference-deletion-cas test HEAD")
            .target()
            .required("read reference-deletion-cas test HEAD target");
        repository
            .reference(
                "refs/soda/expected-old",
                target,
                false,
                "create expected-old reference",
            )
            .required("create expected-old reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .delete_reference("refs/soda/expected-old", Some(target))
            .required("delete reference with matching expected old target");

        assert!(matches!(
            discovered.resolve_reference("refs/soda/expected-old"),
            Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn reference_deletion_rejects_invalid_names_and_stale_expected_old_without_mutation() {
        let (test_repository, repository) = committed_test_repository("reference-deletion-stale");
        let first_target = repository
            .head()
            .required("read first reference-deletion-stale test HEAD")
            .target()
            .required("read first reference-deletion-stale test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second reference-deletion-stale test HEAD")
            .target()
            .required("read second reference-deletion-stale test HEAD target");
        repository
            .reference(
                "refs/soda/stale",
                second_target,
                false,
                "create stale-reference test reference",
            )
            .required("create stale-reference test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for name in ["", "refs/soda/bad name"] {
            let error = discovered
                .delete_reference(name, None)
                .required_err("invalid reference name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
            ));
        }

        let stale = discovered
            .delete_reference("refs/soda/stale", Some(first_target))
            .required_err("stale expected old target must fail");
        assert!(matches!(
            stale,
            GitRepositoryError::Reference(details) if details.code == "StaleReference"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/soda/stale")
                .required("resolve preserved stale reference")
                .target,
            Some(second_target)
        );
        drop(repository);
    }

    #[test]
    fn delete_reference_deref_removes_direct_reference() {
        let (test_repository, repository) =
            committed_test_repository("delete-reference-deref-direct");
        let target = repository
            .head()
            .required("read direct delete-reference-deref test HEAD")
            .target()
            .required("read direct delete-reference-deref test HEAD target");
        repository
            .reference(
                "refs/soda/delete-deref-direct",
                target,
                false,
                "create direct delete-reference-deref test reference",
            )
            .required("create direct delete-reference-deref test reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .delete_reference_deref("refs/soda/delete-deref-direct", None)
            .required("delete direct reference through dereferencing delete");

        assert!(matches!(
            discovered.resolve_reference("refs/soda/delete-deref-direct"),
            Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn delete_reference_deref_removes_symbolic_target_and_preserves_symbolic_reference() {
        let (test_repository, repository) =
            committed_test_repository("delete-reference-deref-symbolic");
        let target = repository
            .head()
            .required("read symbolic delete-reference-deref test HEAD")
            .target()
            .required("read symbolic delete-reference-deref test HEAD target");
        let target_name = "refs/soda/delete-deref-target";
        let symbolic_name = "refs/soda/delete-deref-symbolic";
        repository
            .reference(
                target_name,
                target,
                false,
                "create symbolic delete-reference-deref target",
            )
            .required("create symbolic delete-reference-deref target");
        repository
            .reference_symbolic(
                symbolic_name,
                target_name,
                false,
                "create symbolic delete-reference-deref reference",
            )
            .required("create symbolic delete-reference-deref reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .delete_reference_deref(symbolic_name, None)
            .required("delete symbolic target through dereferencing delete");

        let symbolic = repository
            .find_reference(symbolic_name)
            .required("read preserved symbolic delete-reference-deref reference");
        assert_eq!(
            symbolic
                .symbolic_target()
                .required("read preserved symbolic delete-reference-deref target"),
            Some(target_name)
        );
        drop(symbolic);
        assert!(matches!(
            repository.find_reference(target_name),
            Err(error) if error.code() == git2::ErrorCode::NotFound
        ));
        drop(repository);
    }

    #[test]
    fn delete_reference_deref_honors_matching_and_stale_expected_old() {
        let (test_repository, repository) =
            committed_test_repository("delete-reference-deref-expected-old");
        let first_target = repository
            .head()
            .required("read first delete-reference-deref expected-old HEAD")
            .target()
            .required("read first delete-reference-deref expected-old HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second delete-reference-deref expected-old HEAD")
            .target()
            .required("read second delete-reference-deref expected-old HEAD target");
        let target_name = "refs/soda/delete-deref-expected-target";
        let symbolic_name = "refs/soda/delete-deref-expected-symbolic";
        repository
            .reference(
                target_name,
                second_target,
                false,
                "create matching delete-reference-deref target",
            )
            .required("create matching delete-reference-deref target");
        repository
            .reference_symbolic(
                symbolic_name,
                target_name,
                false,
                "create matching delete-reference-deref reference",
            )
            .required("create matching delete-reference-deref reference");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .delete_reference_deref(symbolic_name, Some(second_target))
            .required("delete symbolic target with matching expected old target");
        assert_eq!(
            repository
                .find_reference(symbolic_name)
                .required("read symbolic reference after matching delete")
                .symbolic_target()
                .required("read symbolic target after matching delete"),
            Some(target_name)
        );
        assert!(matches!(
            repository.find_reference(target_name),
            Err(error) if error.code() == git2::ErrorCode::NotFound
        ));

        repository
            .reference(
                target_name,
                second_target,
                false,
                "recreate stale delete-reference-deref target",
            )
            .required("recreate stale delete-reference-deref target");
        let stale = discovered
            .delete_reference_deref(symbolic_name, Some(first_target))
            .required_err("stale expected old target must fail after dereferencing");
        assert!(matches!(
            stale,
            GitRepositoryError::Reference(details) if details.code == "StaleReference"
        ));
        assert_eq!(
            discovered
                .resolve_reference(target_name)
                .required("resolve preserved stale delete-reference-deref target")
                .target,
            Some(second_target)
        );
        drop(repository);
    }

    #[test]
    fn delete_reference_deref_reports_missing_reference() {
        let (test_repository, repository) =
            committed_test_repository("delete-reference-deref-missing");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let missing = discovered
            .delete_reference_deref("refs/soda/delete-deref-missing", None)
            .required_err("missing delete-reference-deref reference must fail");

        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn delete_reference_deref_rejects_invalid_names() {
        let (test_repository, repository) =
            committed_test_repository("delete-reference-deref-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for name in ["", "refs/soda/delete-deref-bad name"] {
            let error = discovered
                .delete_reference_deref(name, None)
                .required_err("invalid delete-reference-deref name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidReferenceName"
            ));
        }
        drop(repository);
    }

    #[test]
    fn tag_reference_creates_a_lightweight_tag_at_committed_head() {
        let (test_repository, repository) = committed_test_repository("tag-head");
        let head = repository.head().required("read test HEAD");
        let head_oid = head.target().required("read test HEAD target");
        drop(head);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let created = discovered
            .create_lightweight_tag("v1.0.0", None)
            .required("create lightweight tag at HEAD");

        assert_eq!(created.name, "refs/tags/v1.0.0");
        assert_eq!(created.target, Some(head_oid));
        assert_eq!(created.symbolic_target, None);
        assert_eq!(
            discovered
                .resolve_reference("refs/tags/v1.0.0")
                .required("resolve created tag"),
            created
        );
        drop(repository);
    }

    #[test]
    fn tag_reference_creates_a_lightweight_tag_at_an_explicit_target() {
        let (test_repository, repository) = committed_test_repository("tag-target");
        let first_head = repository.head().required("read first test HEAD");
        let first_target = first_head.target().required("read first test HEAD target");
        drop(first_head);
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second test HEAD")
            .target()
            .required("read second test HEAD target");
        assert_ne!(first_target, second_target);

        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let created = discovered
            .create_lightweight_tag("before-second-commit", Some(first_target))
            .required("create lightweight tag at explicit target");

        assert_eq!(created.target, Some(first_target));
        assert_eq!(
            discovered
                .resolve_reference("refs/tags/before-second-commit")
                .required("resolve explicit-target tag")
                .target,
            Some(first_target)
        );
        drop(repository);
    }

    #[test]
    fn tag_reference_rejects_duplicate_creation_without_mutating_the_target() {
        let (test_repository, repository) = committed_test_repository("tag-duplicate");
        let target = repository
            .head()
            .required("read test HEAD")
            .target()
            .required("read test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_lightweight_tag("stable", Some(target))
            .required("create initial lightweight tag");

        let error = discovered
            .create_lightweight_tag("stable", Some(target))
            .required_err("duplicate lightweight tag must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/tags/stable")
                .required("resolve original tag")
                .target,
            Some(target)
        );
        drop(repository);
    }

    #[test]
    fn tag_reference_deletes_a_lightweight_tag_and_reports_missing_delete() {
        let (test_repository, repository) = committed_test_repository("tag-delete");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_lightweight_tag("temporary", None)
            .required("create tag to delete");

        discovered
            .delete_lightweight_tag("temporary")
            .required("delete lightweight tag");
        let missing = discovered
            .delete_lightweight_tag("temporary")
            .required_err("deleting a missing tag must fail");

        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(discovered
            .list_references("refs/tags/")
            .required("list tags after delete")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn tag_deletion_handles_an_annotated_tag_and_reports_missing_delete() {
        let (test_repository, repository) = committed_test_repository("annotated-tag-delete");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = TagSignature {
            name: "Release Bot".to_owned(),
            email: "release@example.invalid".to_owned(),
            timestamp_seconds: 1_725_000_000,
            offset_minutes: 0,
        };
        discovered
            .create_annotated_tag("temporary", None, &signature, "temporary release")
            .required("create annotated tag to delete");

        discovered
            .delete_tag("temporary")
            .required("delete annotated tag");
        let missing = discovered
            .delete_tag("temporary")
            .required_err("deleting a missing annotated tag must fail");

        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(discovered
            .list_references("refs/tags/")
            .required("list tags after annotated tag delete")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn tag_reference_rejects_invalid_names_before_repository_mutation() {
        let (test_repository, repository) = committed_test_repository("tag-invalid-name");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for name in ["", "bad tag", "../unsafe"] {
            let error = discovered
                .create_lightweight_tag(name, None)
                .required_err("invalid tag name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidTagName"
            ));
        }
        assert!(discovered
            .list_references("refs/tags/")
            .required("list tags after invalid names")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn tag_reference_rejects_an_unborn_head_when_no_target_is_supplied() {
        let test_repository = TestRepository::new("tag-unborn");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .create_lightweight_tag("future", None)
            .required_err("unborn HEAD must reject implicit tag target");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
        assert!(discovered
            .list_references("refs/tags/")
            .required("list tags after unborn-head rejection")
            .is_empty());
    }

    #[test]
    fn branch_reference_creates_a_local_branch_at_committed_head_without_changing_head() {
        let (test_repository, repository) = committed_test_repository("branch-head");
        let before_head = repository.head().required("read test HEAD");
        let before_name = before_head
            .name()
            .required("read test HEAD name")
            .to_owned();
        let head_oid = before_head.target().required("read test HEAD target");
        drop(before_head);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let created = discovered
            .create_local_branch("feature", None)
            .required("create local branch at HEAD");

        assert_eq!(created.name, "refs/heads/feature");
        assert_eq!(created.target, Some(head_oid));
        assert_eq!(created.symbolic_target, None);
        let after_head = repository.head().required("read unchanged test HEAD");
        assert_eq!(
            after_head.name().required("read unchanged test HEAD name"),
            before_name.as_str()
        );
        assert_eq!(after_head.target(), Some(head_oid));
        assert_eq!(discovered.info().head, Some(head_oid.to_string()));
        drop(after_head);
        drop(repository);
    }

    #[test]
    fn branch_reference_creates_a_local_branch_at_an_explicit_target() {
        let (test_repository, repository) = committed_test_repository("branch-target");
        let first_target = repository
            .head()
            .required("read first test HEAD")
            .target()
            .required("read first test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second test HEAD")
            .target()
            .required("read second test HEAD target");
        assert_ne!(first_target, second_target);

        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let created = discovered
            .create_local_branch("before-second-commit", Some(first_target))
            .required("create local branch at explicit target");

        assert_eq!(created.name, "refs/heads/before-second-commit");
        assert_eq!(created.target, Some(first_target));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/before-second-commit")
                .required("resolve explicit-target branch")
                .target,
            Some(first_target)
        );
        assert_eq!(discovered.info().head, Some(second_target.to_string()));
        drop(repository);
    }

    #[test]
    fn branch_reference_rejects_duplicate_creation_without_mutating_the_target() {
        let (test_repository, repository) = committed_test_repository("branch-duplicate");
        let first_target = repository
            .head()
            .required("read first test HEAD")
            .target()
            .required("read first test HEAD target");
        commit_file(&repository, "tracked.txt", "second");
        let second_target = repository
            .head()
            .required("read second test HEAD")
            .target()
            .required("read second test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_local_branch("stable", Some(first_target))
            .required("create initial local branch");

        let error = discovered
            .create_local_branch("stable", Some(second_target))
            .required_err("duplicate local branch must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/stable")
                .required("resolve original local branch")
                .target,
            Some(first_target)
        );
        assert_eq!(discovered.info().head, Some(second_target.to_string()));
        drop(repository);
    }

    #[test]
    fn branch_reference_deletes_a_local_branch_and_reports_missing_delete() {
        let (test_repository, repository) = committed_test_repository("branch-delete");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_local_branch("temporary", None)
            .required("create local branch to delete");

        discovered
            .delete_local_branch("temporary")
            .required("delete local branch");
        let missing = discovered
            .delete_local_branch("temporary")
            .required_err("deleting a missing local branch must fail");

        assert!(matches!(
            missing,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert!(matches!(
            discovered.resolve_reference("refs/heads/temporary"),
            Err(GitRepositoryError::Reference(details)) if details.code == "NotFound"
        ));
        drop(repository);
    }

    #[test]
    fn branch_reference_rejects_invalid_names_before_repository_mutation() {
        let (test_repository, repository) = committed_test_repository("branch-invalid-name");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for name in ["", "bad branch", "../unsafe"] {
            let create_error = discovered
                .create_local_branch(name, None)
                .required_err("invalid branch name must fail creation");
            assert!(matches!(
                create_error,
                GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
            ));
            let delete_error = discovered
                .delete_local_branch(name)
                .required_err("invalid branch name must fail deletion");
            assert!(matches!(
                delete_error,
                GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
            ));
        }
        assert!(!discovered
            .list_references("refs/heads/")
            .required("list branches after invalid names")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn branch_reference_rejects_an_unborn_head_when_no_target_is_supplied() {
        let test_repository = TestRepository::new("branch-unborn");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .create_local_branch("future", None)
            .required_err("unborn HEAD must reject implicit branch target");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
        assert!(discovered
            .list_references("refs/heads/")
            .required("list branches after unborn-head rejection")
            .is_empty());
    }

    #[test]
    fn fast_forward_local_branch_allows_equal_tip_without_changing_repository_state() {
        let (test_repository, repository) = committed_test_repository("branch-fast-forward-equal");
        let current = repository
            .head()
            .required("read equal-tip test HEAD")
            .target()
            .required("read equal-tip test HEAD target");
        repository
            .reference("refs/heads/main", current, false, "create equal-tip branch")
            .required("create equal-tip branch");
        repository
            .reference(
                "refs/heads/unrelated",
                current,
                false,
                "create unrelated branch",
            )
            .required("create unrelated branch");
        let before_head = repository
            .head()
            .required("read equal-tip HEAD")
            .name()
            .required("read equal-tip HEAD name")
            .to_owned();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .fast_forward_local_branch("main", current)
            .required("fast-forward equal local branch");

        assert_eq!(updated.name, "refs/heads/main");
        assert_eq!(updated.target, Some(current));
        assert_eq!(discovered.info().head, Some(current.to_string()));
        assert_eq!(
            repository
                .head()
                .required("read unchanged equal-tip HEAD")
                .name()
                .required("read unchanged equal-tip HEAD name"),
            before_head
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/unrelated")
                .required("resolve unchanged unrelated branch")
                .target,
            Some(current)
        );
        drop(repository);
    }

    #[test]
    fn fast_forward_local_branch_allows_a_descendant_target() {
        let (test_repository, repository) =
            committed_test_repository("branch-fast-forward-descendant");
        let first = repository
            .head()
            .required("read descendant test HEAD")
            .target()
            .required("read descendant test HEAD target");
        repository
            .reference(
                "refs/heads/feature",
                first,
                false,
                "create descendant branch",
            )
            .required("create descendant branch");
        commit_file(&repository, "tracked.txt", "descendant");
        let second = repository
            .head()
            .required("read descendant test updated HEAD")
            .target()
            .required("read descendant test updated HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let updated = discovered
            .fast_forward_local_branch("feature", second)
            .required("fast-forward descendant local branch");

        assert_eq!(updated.target, Some(second));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/feature")
                .required("resolve fast-forwarded branch")
                .target,
            Some(second)
        );
        drop(repository);
    }

    #[test]
    fn fast_forward_local_branch_rejects_a_non_descendant_without_mutation() {
        let (test_repository, repository) =
            committed_test_repository("branch-fast-forward-non-descendant");
        let first = repository
            .head()
            .required("read non-descendant test HEAD")
            .target()
            .required("read non-descendant test HEAD target");
        repository
            .reference(
                "refs/heads/feature",
                first,
                false,
                "create non-descendant branch",
            )
            .required("create non-descendant branch");
        commit_file(&repository, "tracked.txt", "second");
        let second = repository
            .head()
            .required("read non-descendant updated HEAD")
            .target()
            .required("read non-descendant updated HEAD target");
        let tree = repository
            .treebuilder(None)
            .required("create non-descendant tree builder")
            .write()
            .required("write non-descendant tree");
        let tree = repository
            .find_tree(tree)
            .required("find non-descendant tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create non-descendant test signature");
        let unrelated = repository
            .commit(None, &signature, &signature, "unrelated", &tree, &[])
            .required("create non-descendant commit");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .fast_forward_local_branch("feature", unrelated)
            .required_err("non-descendant fast-forward must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "FastForwardRequired"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/feature")
                .required("resolve unchanged non-descendant branch")
                .target,
            Some(first)
        );
        assert_eq!(discovered.info().head, Some(second.to_string()));
        drop(tree);
        drop(repository);
    }

    #[test]
    fn fast_forward_local_branch_rejects_missing_and_invalid_inputs() {
        let (test_repository, repository) =
            committed_test_repository("branch-fast-forward-invalid");
        let current = repository
            .head()
            .required("read invalid-input test HEAD")
            .target()
            .required("read invalid-input test HEAD target");
        repository
            .reference(
                "refs/heads/feature",
                current,
                false,
                "create invalid-input branch",
            )
            .required("create invalid-input branch");
        let blob = repository
            .blob(b"not a commit")
            .required("create invalid fast-forward target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing fast-forward target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for (name, target, expected_code) in [
            ("missing", missing, "NotFound"),
            ("invalid", blob, "InvalidCommitStart"),
        ] {
            let error = discovered
                .fast_forward_local_branch("feature", target)
                .required_err("invalid fast-forward target must fail");
            assert!(
                matches!(
                    error,
                    GitRepositoryError::Reference(details) if details.code == expected_code
                ),
                "{name} target returned an unexpected error"
            );
        }
        for name in ["", "bad branch"] {
            let error = discovered
                .fast_forward_local_branch(name, current)
                .required_err("invalid branch name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
            ));
        }
        let missing_branch = discovered
            .fast_forward_local_branch("missing", current)
            .required_err("missing branch must fail");
        assert!(matches!(
            missing_branch,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/feature")
                .required("resolve unchanged invalid-input branch")
                .target,
            Some(current)
        );
        drop(repository);
    }

    #[test]
    fn fast_forward_local_branch_preserves_head_index_worktree_and_unrelated_refs() {
        let (test_repository, repository) =
            committed_test_repository("branch-fast-forward-preserve");
        let first = repository
            .head()
            .required("read preservation test HEAD")
            .target()
            .required("read preservation test HEAD target");
        repository
            .reference(
                "refs/heads/feature",
                first,
                false,
                "create preservation branch",
            )
            .required("create preservation branch");
        repository
            .reference(
                "refs/heads/unrelated",
                first,
                false,
                "create preservation unrelated branch",
            )
            .required("create preservation unrelated branch");
        let before_head = repository
            .head()
            .required("read preservation HEAD")
            .name()
            .required("read preservation HEAD name")
            .to_owned();
        commit_file(&repository, "tracked.txt", "preserved");
        let second = repository
            .head()
            .required("read preservation updated HEAD")
            .target()
            .required("read preservation updated HEAD target");
        fs::write(test_repository.path().join("untracked.txt"), "untracked")
            .required("write preservation untracked file");
        fs::write(test_repository.path().join("staged.txt"), "staged")
            .required("write preservation staged file");
        let mut index = repository.index().required("read preservation index");
        index
            .add_path(Path::new("staged.txt"))
            .required("stage preservation file");
        index.write().required("write preservation index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read preservation worktree status");

        discovered
            .fast_forward_local_branch("feature", second)
            .required("fast-forward preservation branch");

        assert_eq!(
            repository
                .head()
                .required("read preserved HEAD")
                .name()
                .required("read preserved HEAD name"),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read preserved worktree status"),
            before_status
        );
        assert_eq!(
            discovered
                .resolve_reference("refs/heads/unrelated")
                .required("resolve preserved unrelated branch")
                .target,
            Some(first)
        );
        drop(repository);
    }

    #[test]
    fn merge_ff_only_updates_an_attached_head_and_hard_resets_the_worktree() {
        let (test_repository, repository) = committed_test_repository("merge-ff-only-attached");
        commit_file(&repository, "tracked.txt", "base");
        let current = repository
            .head()
            .required("read attached merge current HEAD")
            .target()
            .required("attached merge current HEAD has a target");
        let target = child_commit(&repository, current, "target");
        let branch_name = repository
            .head()
            .required("read attached merge branch")
            .name()
            .required("attached merge HEAD has a branch name")
            .to_owned();
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write attached merge staged change");
        let mut index = repository.index().required("read attached merge index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage attached merge change");
        index.write().required("write attached merge index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write attached merge working change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .merge_ff_only(target)
            .required("merge attached fast-forward");

        assert!(!repository
            .head_detached()
            .required("read attached merge HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read attached merge HEAD")
                .name()
                .required("attached merge HEAD has a name"),
            branch_name
        );
        assert_eq!(
            repository
                .head()
                .required("read attached merge target")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read attached merge worktree"),
            "target"
        );
        assert!(discovered
            .worktree_status()
            .required("read attached merge status")
            .is_empty());
    }

    #[test]
    fn merge_ff_only_updates_a_detached_head_without_moving_its_branch() {
        let (test_repository, repository) = committed_test_repository("merge-ff-only-detached");
        commit_file(&repository, "tracked.txt", "base");
        let current = repository
            .head()
            .required("read detached merge current HEAD")
            .target()
            .required("detached merge current HEAD has a target");
        let branch_name = repository
            .head()
            .required("read detached merge branch")
            .name()
            .required("detached merge branch has a name")
            .to_owned();
        let target = child_commit(&repository, current, "target");
        repository
            .set_head_detached(current)
            .required("detach merge test HEAD");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .merge_ff_only(target)
            .required("merge detached fast-forward");

        assert!(repository
            .head_detached()
            .required("read detached merge HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read detached merge HEAD")
                .name()
                .required("detached merge HEAD has a name"),
            "HEAD"
        );
        assert_eq!(
            repository
                .head()
                .required("read detached merge target")
                .target(),
            Some(target)
        );
        assert_eq!(
            repository
                .find_reference(&branch_name)
                .required("read detached merge branch")
                .target(),
            Some(current)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read detached merge worktree"),
            "target"
        );
        assert!(discovered
            .worktree_status()
            .required("read detached merge status")
            .is_empty());
    }

    #[test]
    fn merge_ff_only_treats_an_equal_tip_as_a_no_op() {
        let (test_repository, repository) = committed_test_repository("merge-ff-only-equal");
        commit_file(&repository, "tracked.txt", "current");
        let current = repository
            .head()
            .required("read equal merge HEAD")
            .target()
            .required("equal merge HEAD has a target");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write equal merge working change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read equal merge status");

        discovered
            .merge_ff_only(current)
            .required("merge equal fast-forward");

        assert_eq!(
            repository
                .head()
                .required("read equal merge target")
                .target(),
            Some(current)
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read unchanged equal merge status"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read unchanged equal merge worktree"),
            "working"
        );
    }

    #[test]
    fn merge_ff_only_rejects_backward_and_divergent_targets_without_mutation() {
        let (test_repository, repository) = committed_test_repository("merge-ff-only-order");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read ordered merge base HEAD")
            .target()
            .required("ordered merge base HEAD has a target");
        let divergent = child_commit(&repository, base, "divergent");
        commit_file(&repository, "tracked.txt", "current");
        let current = repository
            .head()
            .required("read ordered merge current HEAD")
            .target()
            .required("ordered merge current HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read ordered merge status");

        for (target, label) in [(base, "backward"), (divergent, "divergent")] {
            let error = discovered
                .merge_ff_only(target)
                .required_err("non-fast-forward merge must fail");
            assert!(
                matches!(
                    error,
                    GitRepositoryError::Reference(details) if details.code == "FastForwardRequired"
                ),
                "{label} merge returned an unexpected error"
            );
            assert_eq!(
                repository
                    .head()
                    .required("read unchanged ordered merge HEAD")
                    .target(),
                Some(current)
            );
            assert_eq!(
                discovered
                    .worktree_status()
                    .required("read unchanged ordered merge status"),
                before_status
            );
        }
    }

    #[test]
    fn merge_ff_only_rejects_invalid_targets_without_mutation() {
        let (test_repository, repository) = committed_test_repository("merge-ff-only-invalid");
        commit_file(&repository, "tracked.txt", "current");
        let current = repository
            .head()
            .required("read invalid merge HEAD")
            .target()
            .required("invalid merge HEAD has a target");
        let invalid = repository
            .blob(b"not a commit")
            .required("create invalid merge target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing merge target");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write invalid merge working change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read invalid merge status");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read invalid merge worktree");

        for (target, expected_code) in [(invalid, "InvalidCommitStart"), (missing, "NotFound")] {
            let error = discovered
                .merge_ff_only(target)
                .required_err("invalid merge target must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == expected_code
            ));
            assert_eq!(
                repository
                    .head()
                    .required("read unchanged invalid merge HEAD")
                    .target(),
                Some(current)
            );
            assert_eq!(
                discovered
                    .worktree_status()
                    .required("read unchanged invalid merge status"),
                before_status
            );
            assert_eq!(
                fs::read_to_string(test_repository.path().join("tracked.txt"))
                    .required("read unchanged invalid merge worktree"),
                before_contents
            );
        }
    }

    #[test]
    fn annotated_tag_creates_a_tag_object_at_committed_head() {
        let (test_repository, repository) = committed_test_repository("annotated-tag-head");
        let head_oid = repository
            .head()
            .required("read test HEAD")
            .target()
            .required("read test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = TagSignature {
            name: "Release Bot".to_owned(),
            email: "release@example.invalid".to_owned(),
            timestamp_seconds: 1_725_000_000,
            offset_minutes: -240,
        };

        let created = discovered
            .create_annotated_tag("v1.0.0", None, &signature, "release v1.0.0")
            .required("create annotated tag");

        assert_eq!(created.name, "refs/tags/v1.0.0");
        let tag_oid = created.target.required("read annotated tag object target");
        let tag = repository
            .find_tag(tag_oid)
            .required("read annotated tag object");
        assert_eq!(
            tag.target()
                .required("read annotated tag target")
                .peel_to_commit()
                .required("peel annotated tag target to commit")
                .id(),
            head_oid
        );
        assert_eq!(
            tag.message().required("read annotated tag message"),
            Some("release v1.0.0")
        );
        let tagger = tag.tagger().required("read annotated tag signature");
        assert_eq!(
            tagger.name().required("read annotated tagger name"),
            signature.name
        );
        assert_eq!(
            tagger.email().required("read annotated tagger email"),
            signature.email
        );
        assert_eq!(tagger.when().seconds(), signature.timestamp_seconds);
        assert_eq!(tagger.when().offset_minutes(), signature.offset_minutes);
    }

    #[test]
    fn annotated_tag_preserves_an_explicit_target_and_signature() {
        let (test_repository, repository) = committed_test_repository("annotated-tag-target");
        let target = repository
            .head()
            .required("read test HEAD")
            .target()
            .required("read test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = TagSignature {
            name: "Snapshot Publisher".to_owned(),
            email: "publisher@example.invalid".to_owned(),
            timestamp_seconds: 1_700_000_123,
            offset_minutes: 330,
        };

        let created = discovered
            .create_annotated_tag(
                "before-release",
                Some(target),
                &signature,
                "annotated target",
            )
            .required("create annotated tag at explicit target");
        let tag_oid = created.target.required("read annotated tag object target");
        let tag = repository
            .find_tag(tag_oid)
            .required("read annotated tag object");

        assert_eq!(
            tag.target()
                .required("read annotated tag target")
                .peel_to_commit()
                .required("peel annotated tag target to commit")
                .id(),
            target
        );
        let tagger = tag.tagger().required("read annotated tag signature");
        assert_eq!(
            tagger.name().required("read annotated tagger name"),
            signature.name
        );
        assert_eq!(
            tagger.email().required("read annotated tagger email"),
            signature.email
        );
        assert_eq!(tagger.when().seconds(), signature.timestamp_seconds);
        assert_eq!(tagger.when().offset_minutes(), signature.offset_minutes);
    }

    #[test]
    fn annotated_tag_rejects_duplicate_creation_without_overwriting_the_original() {
        let (test_repository, repository) = committed_test_repository("annotated-tag-duplicate");
        let target = repository
            .head()
            .required("read test HEAD")
            .target()
            .required("read test HEAD target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = TagSignature {
            name: "Release Bot".to_owned(),
            email: "release@example.invalid".to_owned(),
            timestamp_seconds: 1_725_000_000,
            offset_minutes: 0,
        };
        let created = discovered
            .create_annotated_tag("stable", Some(target), &signature, "first")
            .required("create initial annotated tag");

        let error = discovered
            .create_annotated_tag("stable", Some(target), &signature, "second")
            .required_err("duplicate annotated tag must fail");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "AlreadyExists"
        ));
        assert_eq!(
            discovered
                .resolve_reference("refs/tags/stable")
                .required("resolve original annotated tag")
                .target,
            created.target
        );
        drop(repository);
    }

    #[test]
    fn annotated_tag_rejects_an_unborn_head_when_no_target_is_supplied() {
        let test_repository = TestRepository::new("annotated-tag-unborn");
        Repository::init(test_repository.path()).required("initialize repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = TagSignature {
            name: "Release Bot".to_owned(),
            email: "release@example.invalid".to_owned(),
            timestamp_seconds: 1_725_000_000,
            offset_minutes: 0,
        };

        let error = discovered
            .create_annotated_tag("future", None, &signature, "future release")
            .required_err("unborn HEAD must reject implicit annotated tag target");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "UnbornHead"
        ));
        assert!(discovered
            .list_references("refs/tags/")
            .required("list tags after unborn-head rejection")
            .is_empty());
    }

    fn normalized_path(path: &Path) -> String {
        path.to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("//?/")
            .trim_end_matches('/')
            .to_owned()
    }

    #[test]
    fn discovers_nested_path_and_reports_committed_head_and_clean_state() {
        let test_repository = TestRepository::new("committed");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        commit(&repository);
        let nested_path = test_repository.path().join("nested");
        fs::create_dir(&nested_path).required("create nested path");

        let discovered = GitRepository::discover(&nested_path).required("discover repository");
        let info: &RepositoryInfo = discovered.info();

        assert_eq!(
            normalized_path(&info.git_dir),
            normalized_path(
                &fs::canonicalize(test_repository.path().join(".git"))
                    .required("canonicalize git dir")
            )
        );
        let expected_worktree = normalized_path(
            &fs::canonicalize(test_repository.path()).required("canonicalize worktree"),
        );
        assert_eq!(
            info.worktree.as_deref().map(normalized_path),
            Some(expected_worktree)
        );
        assert!(!info.bare);
        assert_eq!(info.object_format, ObjectFormat::Sha1);
        let head = info.head.as_deref().required("committed HEAD is present");
        assert_eq!(head.len(), 40);
        assert!(head.chars().all(|character| character.is_ascii_hexdigit()));
        assert_eq!(info.state, RepositoryState::Clean);
    }

    #[test]
    fn discovers_worktree_git_file_with_external_git_directory() {
        let (test_repository, repository) = committed_test_repository("discover-git-file");
        commit_file(&repository, "tracked.txt", "tracked");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-linked",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("linked", &linked_path, None)
            .required("create linked worktree");
        let linked_repository = Repository::open(&linked_path).required("open linked worktree");
        let linked_head = linked_repository
            .head()
            .required("read linked worktree HEAD");
        let expected_head = linked_head
            .target()
            .required("linked worktree HEAD has a target")
            .to_string();
        let linked_detached = linked_repository
            .head_detached()
            .required("read linked worktree detached state");
        let expected_head_name = (!linked_detached).then(|| {
            linked_head
                .name()
                .required("linked worktree HEAD has a name")
                .to_owned()
        });
        let expected_git_dir = normalized_path(
            &fs::canonicalize(linked_repository.path()).required("canonicalize linked git dir"),
        );
        let expected_worktree = normalized_path(
            &fs::canonicalize(&linked_path).required("canonicalize linked worktree"),
        );
        let git_file_contents =
            fs::read_to_string(linked_path.join(".git")).required("read linked worktree git file");
        let git_dir_reference = git_file_contents
            .strip_prefix("gitdir: ")
            .required("linked worktree git file has a gitdir entry")
            .trim();
        let git_dir_from_file = PathBuf::from(git_dir_reference);
        let git_dir_from_file = if git_dir_from_file.is_absolute() {
            git_dir_from_file
        } else {
            linked_path.join(git_dir_from_file)
        };
        assert_eq!(
            normalized_path(
                &fs::canonicalize(git_dir_from_file)
                    .required("canonicalize git directory from git file"),
            ),
            expected_git_dir
        );
        assert!(linked_path.join(".git").is_file());
        drop(linked_head);
        drop(linked_repository);
        drop(worktree);
        drop(repository);

        let discovered = GitRepository::discover(&linked_path).required("discover linked worktree");
        let info = discovered.info();
        assert_eq!(normalized_path(&info.git_dir), expected_git_dir);
        assert_eq!(
            info.worktree.as_deref().map(normalized_path),
            Some(expected_worktree)
        );
        assert_eq!(info.head.as_deref(), Some(expected_head.as_str()));
        assert_eq!(info.head_name, expected_head_name);
        assert_eq!(info.detached, linked_detached);
        assert!(!info.bare);
        assert_eq!(info.object_format, ObjectFormat::Sha1);

        drop(discovered);
        fs::remove_dir_all(&linked_path).required("remove linked worktree");
    }

    #[test]
    fn discovers_unborn_head_without_error() {
        let test_repository = TestRepository::new("unborn");
        Repository::init(test_repository.path()).required("initialize repository");

        let discovered =
            GitRepository::discover(test_repository.path()).required("discover repository");

        assert_eq!(discovered.info().head, None);
        assert_eq!(discovered.info().state, RepositoryState::Clean);
    }

    #[test]
    fn reset_hard_updates_an_attached_head_and_hard_resets_the_worktree() {
        let (test_repository, repository) = committed_test_repository("reset-hard-attached");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read reset base HEAD")
            .target()
            .required("reset base HEAD has a target");
        commit_file(&repository, "tracked.txt", "target");
        let target = repository
            .head()
            .required("read reset target HEAD")
            .target()
            .required("reset target HEAD has a target");
        let branch_name = repository
            .head()
            .required("read attached reset HEAD")
            .name()
            .required("attached reset HEAD has a name")
            .to_owned();
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write staged reset change");
        let mut index = repository.index().required("read reset index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage reset change");
        index.write().required("write reset index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write working reset change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .reset_hard(base)
            .required("reset attached HEAD to base");

        assert_eq!(
            repository
                .head()
                .required("read reset attached HEAD")
                .name()
                .required("reset attached HEAD has a name"),
            branch_name
        );
        assert!(!repository
            .head_detached()
            .required("read reset attached HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read reset attached target")
                .target(),
            Some(base)
        );
        assert_ne!(Some(base), Some(target));
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read reset worktree"),
            "base"
        );
        assert!(discovered
            .worktree_status()
            .required("read reset attached status")
            .is_empty());
    }

    #[test]
    fn reset_hard_preserves_a_detached_head_and_hard_resets_the_worktree() {
        let (test_repository, repository) = committed_test_repository("reset-hard-detached");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read detached reset base HEAD")
            .target()
            .required("detached reset base HEAD has a target");
        commit_file(&repository, "tracked.txt", "target");
        let target = repository
            .head()
            .required("read detached reset target HEAD")
            .target()
            .required("detached reset target HEAD has a target");
        let branch_name = repository
            .head()
            .required("read original detached branch")
            .name()
            .required("original detached branch has a name")
            .to_owned();
        repository
            .set_head_detached(target)
            .required("detach reset test HEAD");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write detached reset change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .reset_hard(base)
            .required("reset detached HEAD to base");

        assert!(repository
            .head_detached()
            .required("read reset detached HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read reset detached HEAD")
                .name()
                .required("reset detached HEAD has a name"),
            "HEAD"
        );
        assert_eq!(
            repository
                .head()
                .required("read reset detached target")
                .target(),
            Some(base)
        );
        assert_eq!(
            repository
                .find_reference(&branch_name)
                .required("read original detached branch")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read detached reset worktree"),
            "base"
        );
        assert!(discovered
            .worktree_status()
            .required("read reset detached status")
            .is_empty());
    }

    #[test]
    fn reset_hard_rejects_invalid_and_missing_targets_without_changing_repository_state() {
        let (test_repository, repository) = committed_test_repository("reset-hard-invalid-input");
        commit_file(&repository, "tracked.txt", "committed");
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write rejected reset change");
        let mut index = repository.index().required("read rejected reset index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage rejected reset change");
        index.write().required("write rejected reset index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = repository
            .head()
            .required("read rejected reset HEAD")
            .target();
        let before_status = discovered
            .worktree_status()
            .required("read rejected reset status");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read rejected reset worktree");
        let invalid = repository
            .blob(b"not a commit")
            .required("create invalid reset target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing reset target");

        let invalid_error = discovered
            .reset_hard(invalid)
            .required_err("non-commit reset target must fail");
        assert!(matches!(
            invalid_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after invalid reset target")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after invalid reset target"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after invalid reset target"),
            before_contents
        );

        let missing_error = discovered
            .reset_hard(missing)
            .required_err("missing reset target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after missing reset target")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after missing reset target"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after missing reset target"),
            before_contents
        );
    }

    #[test]
    fn rebase_abort_restores_head_worktree_and_index_and_clears_rebase_state() {
        let (test_repository, repository) = committed_test_repository("rebase-abort-success");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read rebase base HEAD")
            .target()
            .required("rebase base HEAD has a target");
        repository
            .reference(
                "refs/heads/topic",
                base,
                false,
                "create rebase topic branch",
            )
            .required("create rebase topic branch");
        commit_file(&repository, "upstream.txt", "upstream");
        let upstream = repository
            .head()
            .required("read rebase upstream HEAD")
            .target()
            .required("rebase upstream HEAD has a target");
        repository
            .set_head("refs/heads/topic")
            .required("switch to rebase topic branch");
        let base_commit = repository
            .find_commit(base)
            .required("find rebase topic base commit");
        let mut checkout = CheckoutBuilder::new();
        checkout.force().update_index(true);
        repository
            .checkout_tree(base_commit.as_object(), Some(&mut checkout))
            .required("checkout rebase topic base");
        commit_file(&repository, "topic.txt", "topic");
        let topic = repository
            .head()
            .required("read rebase topic HEAD")
            .target()
            .required("rebase topic HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_status = discovered
            .worktree_status()
            .required("read pre-rebase status");
        let before_index_entries = discovered
            .list_index_entries()
            .required("read pre-rebase index");

        let topic_reference = repository
            .find_reference("refs/heads/topic")
            .required("find rebase topic reference");
        let topic_annotated = repository
            .reference_to_annotated_commit(&topic_reference)
            .required("annotate rebase topic reference");
        let upstream_reference = repository
            .find_reference("refs/heads/master")
            .required("find rebase upstream reference");
        let upstream_annotated = repository
            .reference_to_annotated_commit(&upstream_reference)
            .required("annotate rebase upstream reference");
        let mut rebase = repository
            .rebase(
                Some(&topic_annotated),
                Some(&upstream_annotated),
                None,
                None,
            )
            .required("start on-disk rebase");
        rebase
            .next()
            .required("apply rebase operation")
            .required("rebase has a pending operation");
        drop(rebase);
        assert_ne!(repository.state(), git2::RepositoryState::Clean);

        discovered
            .rebase_abort()
            .required("abort in-progress rebase");

        assert_eq!(repository.state(), git2::RepositoryState::Clean);
        assert_eq!(
            repository
                .head()
                .required("read HEAD after rebase abort")
                .name()
                .required("HEAD after rebase abort has a name"),
            "refs/heads/topic"
        );
        assert_eq!(
            repository
                .head()
                .required("read target after rebase abort")
                .target(),
            Some(topic)
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after rebase abort"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("topic.txt"))
                .required("read topic worktree after rebase abort"),
            "topic"
        );
        assert!(!test_repository.path().join("upstream.txt").exists());
        let refreshed_index = GitRepository::discover(test_repository.path())
            .required("rediscover after rebase abort repository")
            .list_index_entries()
            .required("read index after rebase abort");
        assert_eq!(refreshed_index, before_index_entries);
        assert_ne!(topic, upstream);
    }

    #[test]
    fn rebase_abort_rejects_no_rebase_without_mutating_repository_state() {
        let (test_repository, repository) = committed_test_repository("rebase-abort-no-rebase");
        commit_file(&repository, "tracked.txt", "committed");
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write no-rebase staged change");
        let mut index = repository.index().required("read no-rebase index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage no-rebase change");
        index.write().required("write no-rebase index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write no-rebase working change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = repository.head().required("read no-rebase HEAD").target();
        let before_status = discovered
            .worktree_status()
            .required("read no-rebase status");
        let before_index_tree = repository
            .index()
            .required("read no-rebase index tree")
            .write_tree()
            .required("write no-rebase index tree");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read no-rebase worktree");

        let error = discovered
            .rebase_abort()
            .required_err("abort without a rebase must fail");

        assert!(matches!(error, GitRepositoryError::Head(_)));
        assert_eq!(
            repository
                .head()
                .required("read no-rebase HEAD after rejection")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read no-rebase status after rejection"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read no-rebase worktree after rejection"),
            before_contents
        );
        assert_eq!(
            repository
                .index()
                .required("read no-rebase index after rejection")
                .write_tree()
                .required("write no-rebase index tree after rejection"),
            before_index_tree
        );
    }

    #[test]
    fn rebase_onto_head_rewrites_commits_onto_new_base() {
        let (test_repository, repository) = committed_test_repository("rebase-onto-head");
        commit_file(&repository, "base.txt", "base");
        let old_base = repository
            .head()
            .required("read HEAD before rebase")
            .target()
            .required("rebase old base has a target");
        commit_file(&repository, "new-base.txt", "new base");
        let new_base = repository
            .head()
            .required("read new rebase base HEAD")
            .target()
            .required("rebase new base has a target");
        repository
            .reference(
                "refs/heads/topic",
                old_base,
                false,
                "create rebase topic branch",
            )
            .required("create rebase topic branch");
        repository
            .set_head("refs/heads/topic")
            .required("switch to rebase topic branch");
        let old_base_commit = repository
            .find_commit(old_base)
            .required("find rebase old base commit");
        let mut checkout = CheckoutBuilder::new();
        checkout.force().update_index(true);
        repository
            .checkout_tree(old_base_commit.as_object(), Some(&mut checkout))
            .required("checkout rebase old base");
        commit_file(&repository, "topic.txt", "topic");
        let old_tip = repository
            .head()
            .required("read topic tip before rebase")
            .target()
            .required("topic tip before rebase has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let policy_path = test_repository.path().join(".sd").join("config.json");
        fs::create_dir_all(policy_path.parent().required("rebase policy directory"))
            .required("create rebase policy directory");
        fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
            .required("block rebase commits");
        let index_before =
            fs::read(repository.path().join("index")).required("read original index");
        let refusal = discovered
            .rebase_onto(new_base, old_base, "HEAD")
            .required_err("block direct native rebase");
        assert!(refusal.to_string().contains("commit.blocked=true"));
        assert_eq!(
            repository
                .head()
                .required("read refused rebase HEAD")
                .target(),
            Some(old_tip)
        );
        assert_eq!(repository.state(), git2::RepositoryState::Clean);
        assert_eq!(
            fs::read(repository.path().join("index")).required("read preserved index"),
            index_before
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("topic.txt"))
                .required("read preserved topic"),
            "topic"
        );
        fs::write(
            &policy_path,
            r#"{"version":1,"commit":{"blocked":"false"}}"#,
        )
        .required("allow native rebase");
        discovered
            .rebase_onto(new_base, old_base, "HEAD")
            .required("rebase HEAD onto new base");

        let rebased_tip = repository
            .head()
            .required("read topic tip after rebase")
            .target()
            .required("topic tip after rebase has a target");
        assert_ne!(rebased_tip, old_tip);
        assert_eq!(
            repository
                .find_commit(rebased_tip)
                .required("find rebased topic commit")
                .parent_id(0)
                .required("rebased topic has a parent"),
            new_base
        );
        assert_eq!(
            repository
                .find_commit(rebased_tip)
                .required("find rebased topic message")
                .message()
                .required("read rebased topic message"),
            "test"
        );
        assert_eq!(
            repository
                .find_reference("refs/heads/master")
                .required("find new base reference")
                .target(),
            Some(new_base)
        );
        assert_eq!(repository.state(), git2::RepositoryState::Clean);
    }

    #[test]
    fn rebase_onto_named_branch_updates_only_that_branch() {
        let (test_repository, repository) = committed_test_repository("rebase-onto-named");
        commit_file(&repository, "base.txt", "base");
        let old_base = repository
            .head()
            .required("read named rebase old base")
            .target()
            .required("named rebase old base has a target");
        commit_file(&repository, "new-base.txt", "new base");
        let new_base = repository
            .head()
            .required("read named rebase new base")
            .target()
            .required("named rebase new base has a target");
        repository
            .reference(
                "refs/heads/topic",
                old_base,
                false,
                "create named rebase topic branch",
            )
            .required("create named rebase topic branch");
        repository
            .set_head("refs/heads/topic")
            .required("switch to named rebase topic branch");
        let old_base_commit = repository
            .find_commit(old_base)
            .required("find named rebase old base commit");
        let mut checkout = CheckoutBuilder::new();
        checkout.force().update_index(true);
        repository
            .checkout_tree(old_base_commit.as_object(), Some(&mut checkout))
            .required("checkout named rebase old base");
        commit_file(&repository, "topic.txt", "topic");
        let old_tip = repository
            .head()
            .required("read named topic tip before rebase")
            .target()
            .required("named topic tip before rebase has a target");
        repository
            .set_head("refs/heads/master")
            .required("restore named rebase HEAD");
        let new_base_commit = repository
            .find_commit(new_base)
            .required("find named rebase new base commit");
        checkout.force().update_index(true);
        repository
            .checkout_tree(new_base_commit.as_object(), Some(&mut checkout))
            .required("checkout named rebase new base");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .rebase_onto(new_base, old_base, "topic")
            .required("rebase named branch onto new base");

        let topic_tip = repository
            .find_reference("refs/heads/topic")
            .required("read named topic tip after rebase")
            .target()
            .required("named topic tip after rebase has a target");
        assert_ne!(topic_tip, old_tip);
        assert_eq!(
            repository
                .find_commit(topic_tip)
                .required("find named rebased topic commit")
                .parent_id(0)
                .required("named rebased topic has a parent"),
            new_base
        );
        assert_eq!(
            repository
                .head()
                .required("read HEAD after named branch rebase")
                .name()
                .required("HEAD after named branch rebase has a name"),
            "refs/heads/topic"
        );
        assert_eq!(
            repository
                .head()
                .required("read HEAD target after named branch rebase")
                .target(),
            Some(topic_tip)
        );
        assert_eq!(
            repository
                .find_reference("refs/heads/master")
                .required("read unrelated master reference after rebase")
                .target(),
            Some(new_base)
        );
        assert_eq!(repository.state(), git2::RepositoryState::Clean);
    }

    #[test]
    fn rebase_onto_rejects_invalid_input_without_mutating_repository_state() {
        let (test_repository, repository) = committed_test_repository("rebase-onto-invalid");
        commit_file(&repository, "tracked.txt", "content");
        let before_head = repository
            .head()
            .required("read invalid rebase HEAD")
            .target();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let invalid = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create invalid rebase object id");

        let error = discovered
            .rebase_onto(
                invalid,
                before_head
                    .required("invalid rebase HEAD has a target")
                    .to_owned(),
                "HEAD",
            )
            .required_err("invalid rebase input must fail");

        assert!(matches!(error, GitRepositoryError::Reference(_)));
        assert_eq!(
            repository
                .head()
                .required("read invalid rebase HEAD after rejection")
                .target(),
            before_head
        );
        assert_eq!(repository.state(), git2::RepositoryState::Clean);
    }

    #[test]
    fn checkout_branch_updates_symbolic_head_index_and_worktree_from_detached_head() {
        let (test_repository, repository) = committed_test_repository("checkout-branch-success");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read checkout branch base HEAD")
            .target()
            .required("checkout branch base HEAD has a target");
        commit_file(&repository, "tracked.txt", "target");
        let target = repository
            .head()
            .required("read checkout branch target HEAD")
            .target()
            .required("checkout branch target HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .create_local_branch("feature", Some(base))
            .required("create checkout branch target");
        repository
            .set_head_detached(target)
            .required("detach checkout branch HEAD");
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write checkout branch staged change");
        let mut index = repository.index().required("read checkout branch index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage checkout branch change");
        index.write().required("write checkout branch index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write checkout branch working change");

        discovered
            .checkout_branch("feature")
            .required("checkout existing branch from detached HEAD");

        assert!(!repository
            .head_detached()
            .required("read checkout branch HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read checkout branch HEAD")
                .name()
                .required("checkout branch HEAD has a name"),
            "refs/heads/feature"
        );
        assert_eq!(
            repository
                .head()
                .required("read checkout branch target")
                .target(),
            Some(base)
        );
        assert_eq!(
            repository
                .find_reference("refs/heads/feature")
                .required("read checkout branch reference")
                .target(),
            Some(base)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read checkout branch worktree"),
            "base"
        );
        let base_tree = repository
            .find_commit(base)
            .required("read checkout branch base commit")
            .tree()
            .required("read checkout branch base tree");
        let refreshed_index = GitRepository::discover(test_repository.path())
            .required("rediscover checkout branch repository")
            .list_index_entries()
            .required("read checkout branch replaced index");
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == "tracked.txt" && entry.stage == 0)
                .required("checkout branch replaced index has tracked file")
                .oid,
            base_tree
                .get_path(Path::new("tracked.txt"))
                .required("read checkout branch base tree file")
                .id()
        );
        assert!(discovered
            .worktree_status()
            .required("read checkout branch status")
            .is_empty());
    }

    #[test]
    fn checkout_branch_rejects_invalid_and_missing_names_without_changing_repository_state() {
        let (test_repository, repository) = committed_test_repository("checkout-branch-invalid");
        commit_file(&repository, "tracked.txt", "committed");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write rejected checkout branch change");
        let mut index = repository
            .index()
            .required("read rejected checkout branch index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage rejected checkout branch change");
        index
            .write()
            .required("write rejected checkout branch index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write rejected checkout branch working change");
        let before_head = repository
            .head()
            .required("read rejected checkout branch HEAD");
        let before_target = before_head.target();
        let before_name = before_head
            .name()
            .required("rejected checkout branch HEAD has a name")
            .to_owned();
        let before_status = discovered
            .worktree_status()
            .required("read rejected checkout branch status");
        let before_index = discovered
            .list_index_entries()
            .required("read rejected checkout branch index entries");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read rejected checkout branch worktree");
        drop(before_head);

        for name in ["", "bad branch", "../unsafe"] {
            let error = discovered
                .checkout_branch(name)
                .required_err("invalid checkout branch name must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Reference(details) if details.code == "InvalidBranchName"
            ));
            assert_eq!(
                repository
                    .head()
                    .required("read HEAD after invalid checkout branch name")
                    .target(),
                before_target
            );
            assert_eq!(
                repository
                    .head()
                    .required("read branch after invalid checkout branch name")
                    .name()
                    .required("branch after invalid checkout branch name has a name"),
                before_name
            );
            assert_eq!(
                discovered
                    .worktree_status()
                    .required("read status after invalid checkout branch name"),
                before_status
            );
            assert_eq!(
                discovered
                    .list_index_entries()
                    .required("read index after invalid checkout branch name"),
                before_index
            );
            assert_eq!(
                fs::read_to_string(test_repository.path().join("tracked.txt"))
                    .required("read worktree after invalid checkout branch name"),
                before_contents
            );
        }

        let error = discovered
            .checkout_branch("missing")
            .required_err("missing checkout branch must fail");
        assert!(matches!(
            error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after missing checkout branch")
                .target(),
            before_target
        );
        assert_eq!(
            repository
                .head()
                .required("read branch after missing checkout branch")
                .name()
                .required("branch after missing checkout branch has a name"),
            before_name
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after missing checkout branch"),
            before_status
        );
        assert_eq!(
            discovered
                .list_index_entries()
                .required("read index after missing checkout branch"),
            before_index
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after missing checkout branch"),
            before_contents
        );
    }

    #[test]
    fn checkout_detached_updates_head_index_and_worktree_preserving_branch_reference() {
        let (test_repository, repository) = committed_test_repository("checkout-detached-success");
        commit_file(&repository, "tracked.txt", "base");
        let base = repository
            .head()
            .required("read checkout base HEAD")
            .target()
            .required("checkout base HEAD has a target");
        commit_file(&repository, "tracked.txt", "target");
        let target = repository
            .head()
            .required("read checkout target HEAD")
            .target()
            .required("checkout target HEAD has a target");
        let branch_name = repository
            .head()
            .required("read checkout attached HEAD")
            .name()
            .required("checkout attached HEAD has a name")
            .to_owned();
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write checkout staged change");
        let mut index = repository.index().required("read checkout index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage checkout change");
        index.write().required("write checkout index");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write checkout working change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .checkout_detached(base)
            .required("checkout detached HEAD to base");

        assert!(repository
            .head_detached()
            .required("read checkout detached HEAD state"));
        assert_eq!(
            repository
                .head()
                .required("read checkout detached HEAD")
                .target(),
            Some(base)
        );
        assert_eq!(
            repository
                .find_reference(&branch_name)
                .required("read checkout original branch")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read checkout worktree"),
            "base"
        );
        let base_tree = repository
            .find_commit(base)
            .required("read checkout base commit")
            .tree()
            .required("read checkout base tree");
        let refreshed_index = GitRepository::discover(test_repository.path())
            .required("rediscover checkout repository")
            .list_index_entries()
            .required("read checkout replaced index");
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == "tracked.txt" && entry.stage == 0)
                .required("checkout replaced index has tracked file")
                .oid,
            base_tree
                .get_path(Path::new("tracked.txt"))
                .required("read checkout base tree file")
                .id()
        );
        assert!(discovered
            .worktree_status()
            .required("read checkout status")
            .is_empty());
    }

    #[test]
    fn checkout_detached_rejects_invalid_and_missing_targets_without_changing_repository_state() {
        let (test_repository, repository) = committed_test_repository("checkout-detached-invalid");
        commit_file(&repository, "tracked.txt", "committed");
        fs::write(test_repository.path().join("tracked.txt"), "staged")
            .required("write rejected checkout change");
        let mut index = repository.index().required("read rejected checkout index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage rejected checkout change");
        index.write().required("write rejected checkout index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = repository
            .head()
            .required("read rejected checkout HEAD")
            .target();
        let before_branch = repository
            .head()
            .required("read rejected checkout branch")
            .name()
            .required("rejected checkout branch has a name")
            .to_owned();
        let before_status = discovered
            .worktree_status()
            .required("read rejected checkout status");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read rejected checkout worktree");
        let invalid = repository
            .blob(b"not a commit")
            .required("create invalid checkout target");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing checkout target");

        let invalid_error = discovered
            .checkout_detached(invalid)
            .required_err("non-commit checkout target must fail");
        assert!(matches!(
            invalid_error,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after invalid checkout target")
                .target(),
            before_head
        );
        assert_eq!(
            repository
                .head()
                .required("read branch after invalid checkout target")
                .name()
                .required("branch after invalid checkout target has a name"),
            before_branch
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after invalid checkout target"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after invalid checkout target"),
            before_contents
        );

        let missing_error = discovered
            .checkout_detached(missing)
            .required_err("missing checkout target must fail");
        assert!(matches!(
            missing_error,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_eq!(
            repository
                .head()
                .required("read HEAD after missing checkout target")
                .target(),
            before_head
        );
        assert_eq!(
            discovered
                .worktree_status()
                .required("read status after missing checkout target"),
            before_status
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read worktree after missing checkout target"),
            before_contents
        );
    }

    #[test]
    fn doctor_index_writes_preserve_an_unrelated_nested_lock() {
        let (test_repository, repository) = committed_test_repository("doctor-private-index");
        commit_file(&repository, "tracked.txt", "committed");
        let nested_lock = repository.path().join("index.lock.lock");
        fs::write(&nested_lock, "unrelated lock").required("create unrelated nested lock");
        fs::write(test_repository.path().join("tracked.txt"), "staged edit")
            .required("write staged edit");
        let mut index = repository.index().required("read index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage edit");
        index.write().required("persist edit");
        let original_index = fs::read(repository.path().join("index")).required("snapshot index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let backup = discovered
            .unstage_index_paths(&["tracked.txt".to_owned()])
            .required("unstage through a private index");
        assert_eq!(fs::read(backup).required("read backup"), original_index);
        let persisted = Repository::open(test_repository.path()).required("reopen");
        assert_eq!(
            persisted
                .status_file(Path::new("tracked.txt"))
                .required("read status"),
            git2::Status::WT_MODIFIED
        );
        assert_eq!(
            fs::read_to_string(&nested_lock).required("read retained nested lock"),
            "unrelated lock"
        );
    }

    #[test]
    fn phantom_index_write_preserves_an_unrelated_nested_lock() {
        let (test_repository, repository) = committed_test_repository("phantom-private-index");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read HEAD")
            .target()
            .required("HEAD target");
        let nested_lock = repository.path().join("index.lock.lock");
        fs::write(&nested_lock, "unrelated lock").required("create unrelated nested lock");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .refresh_phantom_path(target, Path::new("tracked.txt"))
            .required("refresh through a private index");
        assert_eq!(
            Repository::open(test_repository.path())
                .required("reopen")
                .status_file(Path::new("tracked.txt"))
                .required("read clean status"),
            git2::Status::CURRENT
        );
        assert_eq!(
            fs::read_to_string(&nested_lock).required("read retained nested lock"),
            "unrelated lock"
        );
    }

    #[test]
    fn doctor_index_write_retries_after_an_invalid_index() {
        let (test_repository, repository) = committed_test_repository("doctor-invalid-index");
        commit_file(&repository, "tracked.txt", "committed");
        let index_path = repository.path().join("index");
        let original = fs::read(&index_path).required("save valid index");
        fs::write(&index_path, "invalid index").required("write invalid index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let error = discovered
            .unstage_index_paths(&["tracked.txt".to_owned()])
            .required_err("reject invalid index");
        assert!(matches!(error, GitRepositoryError::Index(details)
            if details.code == "IndexUnstage" && details.message.contains("index")));
        assert_eq!(
            fs::read_to_string(&index_path).required("read retained invalid index"),
            "invalid index"
        );
        fs::write(&index_path, &original).required("restore valid fixture index");

        let backup = discovered
            .unstage_index_paths(&["tracked.txt".to_owned()])
            .required("retry after failed index edit");
        assert_eq!(fs::read(backup).required("read retry backup"), original);
        assert_eq!(
            Repository::open(test_repository.path())
                .required("reopen")
                .status_file(Path::new("tracked.txt"))
                .required("read clean status"),
            git2::Status::CURRENT
        );
    }

    #[cfg(windows)]
    #[test]
    fn doctor_index_write_retries_after_windows_publication_failure() {
        use std::os::windows::fs::OpenOptionsExt;

        let (test_repository, repository) = committed_test_repository("doctor-publish-failure");
        commit_file(&repository, "tracked.txt", "committed");
        fs::write(test_repository.path().join("tracked.txt"), "staged edit")
            .required("write staged edit");
        let mut index = repository.index().required("read index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage edit");
        index.write().required("persist edit");
        drop(index);
        let index_path = repository.path().join("index");
        let original = fs::read(&index_path).required("save staged index");
        // Windows FILE_SHARE_READ | FILE_SHARE_WRITE permits the snapshot but
        // withholds FILE_SHARE_DELETE, so atomic publication must fail.
        let held_index = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(&index_path)
            .required("hold index against replacement");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .unstage_index_paths(&["tracked.txt".to_owned()])
            .required_err("report publication failure");
        assert!(matches!(error, GitRepositoryError::Index(details)
            if details.code == "IndexUnstage" && details.message.contains("PermissionDenied")));
        assert_eq!(
            fs::read(&index_path).required("read preserved index"),
            original
        );
        drop(held_index);

        let backup = discovered
            .unstage_index_paths(&["tracked.txt".to_owned()])
            .required("retry after publication failure");
        assert_eq!(fs::read(backup).required("read retry backup"), original);
        assert_eq!(
            Repository::open(test_repository.path())
                .required("reopen")
                .status_file(Path::new("tracked.txt"))
                .required("read unstaged status"),
            git2::Status::WT_MODIFIED
        );
    }

    #[test]
    fn refresh_phantom_path_preserves_real_and_staged_changes_on_rejection() {
        let (test_repository, repository) = committed_test_repository("phantom-refresh-edits");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read phantom HEAD")
            .target()
            .required("phantom HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let index_path = repository.path().join("index");
        let before_index = fs::read(&index_path).required("read initial index bytes");
        fs::write(test_repository.path().join("tracked.txt"), "real edit")
            .required("write real edit");

        let error = discovered
            .refresh_phantom_path(target, Path::new("tracked.txt"))
            .required_err("real edit must be rejected");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details)
                if details.message == "phantom path changed during stat refresh"
        ));
        assert_eq!(
            fs::read(&index_path).required("read index after rejected real edit"),
            before_index
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read retained real edit"),
            "real edit"
        );
        let repository = Repository::open(test_repository.path()).required("reopen repository");
        let mut index = repository.index().required("read staged edit index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage real edit");
        index.write().required("persist staged edit");
        let staged_index = fs::read(&index_path).required("read staged index bytes");
        fs::write(test_repository.path().join("tracked.txt"), "later edit")
            .required("write later edit");

        let error = discovered
            .refresh_phantom_path(target, Path::new("tracked.txt"))
            .required_err("staged edit must be rejected");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details)
                if details.message == "phantom path index differs from HEAD"
        ));
        assert_eq!(
            fs::read(&index_path).required("read retained staged index bytes"),
            staged_index
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read retained later edit"),
            "later edit"
        );
        assert_eq!(
            Repository::open(test_repository.path())
                .required("reopen rejected repository")
                .status_file(Path::new("tracked.txt"))
                .required("read retained edit status"),
            git2::Status::INDEX_MODIFIED | git2::Status::WT_MODIFIED
        );
    }

    #[test]
    fn refresh_phantom_path_preserves_index_when_write_is_locked() {
        let (test_repository, repository) = committed_test_repository("phantom-refresh-lock");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read locked refresh HEAD")
            .target()
            .required("locked refresh HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let index_path = repository.path().join("index");
        let before_index = fs::read(&index_path).required("read locked refresh index bytes");
        let lock_path = repository.path().join("index.lock");
        fs::write(&lock_path, "test owns this lock").required("create index writer lock");

        let error = discovered
            .refresh_phantom_path(target, Path::new("tracked.txt"))
            .required_err("locked index must report refresh failure");
        assert!(matches!(
            error,
            GitRepositoryError::Index(details) if details.code == "Locked"
        ));
        assert_eq!(
            fs::read(&index_path).required("read unchanged locked index"),
            before_index
        );
        assert_eq!(
            fs::read_to_string(&lock_path).required("read retained writer lock"),
            "test owns this lock"
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read retained locked refresh file"),
            "committed"
        );
    }

    #[test]
    fn checkout_path_replaces_a_tracked_file_preserving_head_and_unrelated_paths() {
        let (test_repository, repository) = committed_test_repository("checkout-path-file");
        commit_file(&repository, "tracked.txt", "base");
        commit_file(&repository, "unrelated.txt", "base-unrelated");
        let base = repository
            .head()
            .required("read checkout path base HEAD")
            .target()
            .required("checkout path base HEAD has a target");
        commit_file(&repository, "tracked.txt", "target");
        commit_file(&repository, "unrelated.txt", "target-unrelated");
        let target = repository
            .head()
            .required("read checkout path target HEAD")
            .target()
            .required("checkout path target HEAD has a target");
        let branch_name = repository
            .head()
            .required("read checkout path branch")
            .name()
            .required("checkout path branch has a name")
            .to_owned();
        fs::write(
            test_repository.path().join("unrelated.txt"),
            "working-unrelated",
        )
        .required("write checkout path unrelated worktree change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_unrelated_index = discovered
            .list_index_entries()
            .required("read checkout path initial index")
            .into_iter()
            .find(|entry| entry.path == "unrelated.txt")
            .required("checkout path initial index has unrelated file")
            .oid;
        let base_tree = repository
            .find_commit(base)
            .required("read checkout path base commit")
            .tree()
            .required("read checkout path base tree");
        let target_tree = repository
            .find_commit(target)
            .required("read checkout path target commit")
            .tree()
            .required("read checkout path target tree");

        discovered
            .checkout_path(base, Path::new("tracked.txt"))
            .required("checkout tracked path from base commit");

        assert_eq!(
            repository
                .head()
                .required("read checkout path HEAD")
                .name()
                .required("checkout path HEAD has a name"),
            branch_name
        );
        assert_eq!(
            repository
                .head()
                .required("read checkout path target")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("tracked.txt"))
                .required("read checkout path tracked worktree"),
            "base"
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("unrelated.txt"))
                .required("read checkout path unrelated worktree"),
            "working-unrelated"
        );
        let refreshed_index = GitRepository::discover(test_repository.path())
            .required("rediscover checkout path repository")
            .list_index_entries()
            .required("read checkout path refreshed index");
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == "tracked.txt")
                .required("checkout path refreshed index has tracked file")
                .oid,
            base_tree
                .get_path(Path::new("tracked.txt"))
                .required("read checkout path base tracked file")
                .id()
        );
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == "unrelated.txt")
                .required("checkout path refreshed index has unrelated file")
                .oid,
            target_tree
                .get_path(Path::new("unrelated.txt"))
                .required("read checkout path target unrelated file")
                .id()
        );
        assert_eq!(
            refreshed_index
                .iter()
                .find(|entry| entry.path == "unrelated.txt")
                .required("checkout path refreshed index retains unrelated file")
                .oid,
            before_unrelated_index
        );
    }

    #[test]
    fn checkout_path_replaces_a_directory_from_the_target_tree() {
        let (test_repository, repository) = committed_test_repository("checkout-path-directory");
        fs::create_dir_all(
            repository
                .workdir()
                .required("test repository has a worktree")
                .join("nested"),
        )
        .required("create checkout path directory");
        commit_file(&repository, "nested/one.txt", "base-one");
        commit_file(&repository, "nested/two.txt", "base-two");
        let base = repository
            .head()
            .required("read checkout directory base HEAD")
            .target()
            .required("checkout directory base HEAD has a target");
        commit_file(&repository, "nested/one.txt", "target-one");
        commit_file(&repository, "nested/two.txt", "target-two");
        let target = repository
            .head()
            .required("read checkout directory target HEAD")
            .target()
            .required("checkout directory target HEAD has a target");
        fs::write(
            test_repository.path().join("nested").join("one.txt"),
            "working-one",
        )
        .required("write checkout directory first worktree change");
        fs::write(
            test_repository.path().join("nested").join("two.txt"),
            "working-two",
        )
        .required("write checkout directory second worktree change");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .checkout_path(base, Path::new("nested"))
            .required("checkout directory from base commit");

        assert_eq!(
            repository
                .head()
                .required("read checkout directory HEAD")
                .target(),
            Some(target)
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("nested").join("one.txt"))
                .required("read checkout directory first file"),
            "base-one"
        );
        assert_eq!(
            fs::read_to_string(test_repository.path().join("nested").join("two.txt"))
                .required("read checkout directory second file"),
            "base-two"
        );
        let base_tree = repository
            .find_commit(base)
            .required("read checkout directory base commit")
            .tree()
            .required("read checkout directory base tree");
        let refreshed_index = GitRepository::discover(test_repository.path())
            .required("rediscover checkout directory repository")
            .list_index_entries()
            .required("read checkout directory refreshed index");
        for path in ["nested/one.txt", "nested/two.txt"] {
            assert_eq!(
                refreshed_index
                    .iter()
                    .find(|entry| entry.path == path)
                    .required("checkout directory refreshed index has file")
                    .oid,
                base_tree
                    .get_path(Path::new(path))
                    .required("read checkout directory base file")
                    .id()
            );
        }
    }

    #[test]
    fn checkout_path_rejects_invalid_and_missing_inputs_without_changing_repository_state() {
        let (test_repository, repository) = committed_test_repository("checkout-path-invalid");
        commit_file(&repository, "tracked.txt", "committed");
        let target = repository
            .head()
            .required("read rejected checkout path HEAD")
            .target()
            .required("rejected checkout path HEAD has a target");
        fs::write(test_repository.path().join("tracked.txt"), "working")
            .required("write rejected checkout path change");
        let mut index = repository
            .index()
            .required("read rejected checkout path index");
        index
            .add_path(Path::new("tracked.txt"))
            .required("stage rejected checkout path change");
        index.write().required("write rejected checkout path index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_head = repository
            .head()
            .required("read rejected checkout path HEAD")
            .target();
        let before_branch = repository
            .head()
            .required("read rejected checkout path branch")
            .name()
            .required("rejected checkout path branch has a name")
            .to_owned();
        let before_status = discovered
            .worktree_status()
            .required("read rejected checkout path status");
        let before_index = discovered
            .list_index_entries()
            .required("read rejected checkout path index entries");
        let before_contents = fs::read_to_string(test_repository.path().join("tracked.txt"))
            .required("read rejected checkout path worktree");
        let assert_unchanged = || {
            assert_eq!(
                repository
                    .head()
                    .required("read HEAD after rejected checkout path")
                    .target(),
                before_head
            );
            assert_eq!(
                repository
                    .head()
                    .required("read branch after rejected checkout path")
                    .name()
                    .required("rejected checkout path branch has a name"),
                before_branch
            );
            assert_eq!(
                discovered
                    .worktree_status()
                    .required("read status after rejected checkout path"),
                before_status
            );
            assert_eq!(
                discovered
                    .list_index_entries()
                    .required("read index after rejected checkout path"),
                before_index
            );
            assert_eq!(
                fs::read_to_string(test_repository.path().join("tracked.txt"))
                    .required("read worktree after rejected checkout path"),
                before_contents
            );
        };

        for path in [
            Path::new(""),
            Path::new("../outside"),
            Path::new("/absolute"),
        ] {
            let error = discovered
                .checkout_path(target, path)
                .required_err("invalid checkout path must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Index(details) if details.code == "InvalidPath"
            ));
            assert_unchanged();
        }

        let missing_path = discovered
            .checkout_path(target, Path::new("missing.txt"))
            .required_err("missing checkout path must fail");
        assert!(matches!(
                missing_path,
                GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_unchanged();

        let invalid_target = repository
            .blob(b"not a commit")
            .required("create invalid checkout path target");
        let invalid_target_error = discovered
            .checkout_path(invalid_target, Path::new("tracked.txt"))
            .required_err("non-commit checkout path target must fail");
        assert!(matches!(
                invalid_target_error,
                GitRepositoryError::Reference(details) if details.code == "InvalidCommitStart"
        ));
        assert_unchanged();

        let missing_target = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing checkout path target");
        let missing_target_error = discovered
            .checkout_path(missing_target, Path::new("tracked.txt"))
            .required_err("missing checkout path target must fail");
        assert!(matches!(
                missing_target_error,
                GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));
        assert_unchanged();
    }

    #[test]
    fn head_state_reports_symbolic_branch_identity() {
        let (test_repository, repository) = committed_test_repository("head-state-branch");
        let expected_name = {
            let reference = repository.head().required("read branch HEAD");
            reference_name(&reference).required("committed branch HEAD has a name")
        };
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(discovered.info().head_name, Some(expected_name));
        assert!(!discovered.info().detached);
        drop(repository);
    }

    #[test]
    fn head_state_reports_detached_head_without_symbolic_identity() {
        let (test_repository, repository) = committed_test_repository("head-state-detached");
        let head_oid = repository
            .head()
            .required("read detached HEAD source")
            .target()
            .required("read detached HEAD source target");
        repository
            .set_head_detached(head_oid)
            .required("detach test repository HEAD");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(discovered.info().head_name, None);
        assert!(discovered.info().detached);
        drop(repository);
    }

    #[test]
    fn head_state_reports_symbolic_identity_for_an_unborn_head() {
        let test_repository = TestRepository::new("head-state-unborn");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let expected_name = repository
            .find_reference("HEAD")
            .required("read unborn HEAD")
            .symbolic_target()
            .required("unborn HEAD has a symbolic target")
            .required("unborn HEAD symbolic target is present")
            .to_owned();
        drop(repository);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(discovered.info().head, None);
        assert_eq!(discovered.info().head_name, Some(expected_name));
        assert!(!discovered.info().detached);
    }

    #[test]
    fn rejects_sha256_from_local_config_before_mutating_repository_state() {
        let (test_repository, repository) = committed_test_repository("discover-sha256-config");
        commit_file(&repository, "tracked.txt", "tracked");
        let config_path = repository.commondir().join("config");
        drop(repository);

        let mut config = git2::Config::open(&config_path).required("open local repository config");
        config
            .set_str("extensions.objectFormat", "sha256")
            .required("write local SHA-256 object format config");
        drop(config);

        let before = {
            let repository =
                Repository::open(test_repository.path()).required("open configured repository");
            repository_snapshot(&repository)
        };
        assert_eq!(before.object_format_config, Some("sha256".to_owned()));

        let error = match GitRepository::discover(test_repository.path()) {
            Ok(_) => panic!("SHA-256 discovery must be rejected"),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            GitRepositoryError::UnsupportedObjectFormat {
                format: ObjectFormat::Sha256
            }
        ));

        let after = {
            let repository =
                Repository::open(test_repository.path()).required("reopen configured repository");
            repository_snapshot(&repository)
        };
        assert_eq!(after, before);
        assert_eq!(after.object_format_config, Some("sha256".to_owned()));
    }

    #[test]
    fn head_state_preserves_the_existing_head_oid() {
        let (test_repository, repository) = committed_test_repository("head-state-oid");
        let expected_oid = repository
            .head()
            .required("read existing HEAD")
            .target()
            .required("existing HEAD has an object ID");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(discovered.info().head, Some(expected_oid.to_string()));
        drop(repository);
    }

    #[test]
    fn rejects_sha256_through_the_discovery_validation_guard() {
        let error = GitRepository::validate_object_format(ObjectFormat::Sha256)
            .required_err("SHA-256 must be rejected");

        assert!(matches!(
            error,
            GitRepositoryError::UnsupportedObjectFormat {
                format: ObjectFormat::Sha256
            }
        ));
    }

    #[test]
    fn worktree_prune_removes_an_invalid_linked_worktree() {
        let (test_repository, repository) = committed_test_repository("worktree-prune-invalid");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-invalid",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("invalid", &linked_path, None)
            .required("create invalid worktree");
        drop(worktree);
        fs::remove_dir_all(&linked_path).required("remove invalid worktree directory");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_prune()
            .required("prune invalid worktree");

        assert!(repository
            .worktrees()
            .required("list worktrees after prune")
            .is_empty());
    }

    #[test]
    fn worktree_prune_preserves_a_valid_linked_worktree() {
        let (test_repository, repository) = committed_test_repository("worktree-prune-valid");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-valid",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("valid", &linked_path, None)
            .required("create valid worktree");
        drop(worktree);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered.worktree_prune().required("prune valid worktree");

        assert!(linked_path.is_dir());
        assert!(repository.find_worktree("valid").is_ok());
        fs::remove_dir_all(&linked_path).required("remove valid worktree directory");
    }

    #[test]
    fn worktree_prune_is_a_no_op_without_linked_worktrees() {
        let (test_repository, repository) = committed_test_repository("worktree-prune-empty");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_prune()
            .required("prune empty worktree set");

        assert!(repository
            .worktrees()
            .required("list empty worktree set")
            .is_empty());
    }

    #[test]
    fn worktree_remove_force_removes_a_valid_linked_worktree() {
        let (test_repository, repository) = committed_test_repository("worktree-remove-force");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-linked",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("remove-force", &linked_path, None)
            .required("create linked worktree");
        drop(worktree);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_remove_force(&linked_path)
            .required("force-remove linked worktree");

        assert!(!linked_path.exists());
        assert!(repository
            .worktrees()
            .required("list worktrees after force removal")
            .is_empty());
    }

    #[test]
    fn worktree_remove_force_removes_a_populated_linked_worktree() {
        let (test_repository, repository) =
            committed_test_repository("worktree-remove-force-populated");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-linked",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("remove-force-populated", &linked_path, None)
            .required("create linked worktree");
        drop(worktree);
        fs::write(linked_path.join("untracked.txt"), "untracked")
            .required("populate linked worktree");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .worktree_remove_force(&linked_path)
            .required("force-remove populated linked worktree");

        assert!(!linked_path.exists());
        assert!(repository
            .worktrees()
            .required("list worktrees after populated force removal")
            .is_empty());
    }

    #[test]
    fn worktree_remove_force_rejects_an_unknown_path_without_mutation() {
        let (test_repository, repository) =
            committed_test_repository("worktree-remove-force-unknown");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-linked",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("remove-force-unknown", &linked_path, None)
            .required("create linked worktree");
        drop(worktree);
        let unknown_path = linked_path.with_file_name(format!(
            "{}-missing",
            linked_path
                .file_name()
                .required("linked worktree has a directory name")
                .to_string_lossy()
        ));
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .worktree_remove_force(&unknown_path)
            .required_err("reject unknown worktree path");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details)
                if details.code == "NotFound"
                    && details.message.contains("worktree not found")
        ));
        assert!(linked_path.is_dir());
        assert!(repository.find_worktree("remove-force-unknown").is_ok());
        fs::remove_dir_all(&linked_path).required("remove linked worktree directory");
    }

    #[test]
    fn clean_committed_repository_has_empty_worktree_status() {
        let (test_repository, repository) = committed_test_repository("status-clean");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .worktree_status()
            .required("read worktree status")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn tracked_file_modification_is_reported_as_worktree_modified() {
        let (test_repository, repository) = committed_test_repository("status-modified");
        commit_file(&repository, "tracked.txt", "before");
        fs::write(test_repository.path().join("tracked.txt"), "after")
            .required("modify tracked test file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .worktree_status()
                .required("read worktree status"),
            vec![WorktreeEntry {
                path: "tracked.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::Modified],
                conflicted: false,
                ignored: false,
            }]
        );
        drop(repository);
    }

    #[test]
    fn untracked_file_is_reported_as_worktree_new() {
        let (test_repository, repository) = committed_test_repository("status-untracked");
        fs::write(test_repository.path().join("untracked.txt"), "new")
            .required("write untracked test file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .worktree_status()
                .required("read worktree status"),
            vec![WorktreeEntry {
                path: "untracked.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::New],
                conflicted: false,
                ignored: false,
            }]
        );
        drop(repository);
    }

    #[test]
    fn staged_new_file_is_reported_as_index_new() {
        let (test_repository, repository) = committed_test_repository("status-staged-new");
        fs::write(test_repository.path().join("staged.txt"), "staged")
            .required("write staged test file");
        let mut index = repository.index().required("read test index");
        index
            .add_path(Path::new("staged.txt"))
            .required("stage new test file");
        index.write().required("write test index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .worktree_status()
                .required("read worktree status"),
            vec![WorktreeEntry {
                path: "staged.txt".to_owned(),
                staged: vec![ChangeKind::New],
                worktree: vec![],
                conflicted: false,
                ignored: false,
            }]
        );
        drop(repository);
    }

    #[test]
    fn worktree_status_paths_and_entries_are_sorted_and_repeatable() {
        let (test_repository, repository) = committed_test_repository("status-order");
        fs::write(test_repository.path().join("z.txt"), "z").required("write z test file");
        fs::write(test_repository.path().join("a.txt"), "a").required("write a test file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let expected = vec![
            WorktreeEntry {
                path: "a.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::New],
                conflicted: false,
                ignored: false,
            },
            WorktreeEntry {
                path: "z.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::New],
                conflicted: false,
                ignored: false,
            },
        ];

        assert_eq!(
            discovered.worktree_status().required("read first status"),
            expected
        );
        assert_eq!(
            discovered.worktree_status().required("read second status"),
            expected
        );
        drop(repository);
    }

    #[test]
    fn stages_and_rolls_back_an_untracked_file() {
        let (test_repository, repository) = committed_test_repository("stage-untracked");
        fs::write(test_repository.path().join("new.txt"), "new")
            .required("write untracked test file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        assert_eq!(
            discovered.worktree_status().required("read initial status"),
            vec![WorktreeEntry {
                path: "new.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::New],
                conflicted: false,
                ignored: false,
            }]
        );

        let rollback = discovered
            .stage_path(Path::new("new.txt"))
            .required("stage file");
        assert_eq!(
            discovered.worktree_status().required("read staged status"),
            vec![WorktreeEntry {
                path: "new.txt".to_owned(),
                staged: vec![ChangeKind::New],
                worktree: vec![],
                conflicted: false,
                ignored: false,
            }]
        );
        discovered
            .rollback_stage(rollback)
            .required("roll back staged file");
        assert_eq!(
            discovered
                .worktree_status()
                .required("read rolled back status"),
            vec![WorktreeEntry {
                path: "new.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::New],
                conflicted: false,
                ignored: false,
            }]
        );
        drop(repository);
    }

    #[test]
    fn rolls_back_a_staged_modification_to_the_prior_index_entry() {
        let (test_repository, repository) = committed_test_repository("stage-modified");
        commit_file(&repository, "tracked.txt", "before");
        fs::write(test_repository.path().join("tracked.txt"), "after")
            .required("modify tracked test file");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let rollback = discovered
            .stage_path(Path::new("tracked.txt"))
            .required("stage modified file");
        assert_eq!(
            discovered.worktree_status().required("read staged status"),
            vec![WorktreeEntry {
                path: "tracked.txt".to_owned(),
                staged: vec![ChangeKind::Modified],
                worktree: vec![],
                conflicted: false,
                ignored: false,
            }]
        );
        discovered
            .rollback_stage(rollback)
            .required("roll back staged modification");
        assert_eq!(
            discovered
                .worktree_status()
                .required("read rolled back status"),
            vec![WorktreeEntry {
                path: "tracked.txt".to_owned(),
                staged: vec![],
                worktree: vec![ChangeKind::Modified],
                conflicted: false,
                ignored: false,
            }]
        );
        drop(repository);
    }

    #[test]
    fn commit_object_reads_main_repository_policy_from_a_linked_checkout() {
        let (test_repository, repository) = committed_test_repository("commit-policy-linked");
        let linked_path = test_repository.path().join("linked-checkout");
        repository
            .worktree("policy-linked", &linked_path, None)
            .required("create linked checkout");
        let policy_path = test_repository.path().join(".sd").join("config.json");
        fs::create_dir_all(policy_path.parent().required("policy directory"))
            .required("create policy directory");
        fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
            .required("block main repository commits");
        let discovered = GitRepository::discover(&linked_path).required("discover linked checkout");
        let parent = repository
            .head()
            .required("read HEAD")
            .peel_to_commit()
            .required("read parent");
        let signature = GitSignature {
            name: "Policy Test".to_owned(),
            email: "policy@example.invalid".to_owned(),
            timestamp_seconds: parent.time().seconds(),
            offset_minutes: 0,
        };

        let error = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "blocked linked commit",
                &signature,
                &signature,
            )
            .required_err("repository policy must refuse commit creation");
        assert!(error.to_string().contains("commit.blocked"));
        assert!(error.to_string().contains("config.json"));
        let linked_policy = linked_path.join(".sd").join("config.json");
        fs::create_dir_all(linked_policy.parent().required("linked policy directory"))
            .required("create linked policy directory");
        fs::write(
            &linked_policy,
            r#"{"version":1,"commit":{"blocked":"false"}}"#,
        )
        .required("write checkout-local override");
        discovered
            .require_commit_allowed()
            .required_err("checkout-local false must not bypass main repository policy");

        fs::write(
            &policy_path,
            r#"{"version":1,"commit":{"blocked":"false"}}"#,
        )
        .required("allow main repository commits");
        let allowed = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "allowed linked commit",
                &signature,
                &signature,
            )
            .required("same repository handle reads updated permission");
        assert_eq!(
            repository
                .find_commit(allowed)
                .required("read allowed commit")
                .message()
                .required("read allowed commit message"),
            "allowed linked commit"
        );
        fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
            .required("block main repository again");
        discovered
            .require_commit_allowed()
            .required_err("permission is not cached");
    }

    #[test]
    fn commit_object_creates_a_root_commit_without_updating_unborn_head() {
        let test_repository = TestRepository::new("commit-object-root");
        let repository = Repository::init(test_repository.path()).required("initialize repository");
        let tree_id = repository
            .treebuilder(None)
            .required("create root commit tree builder")
            .write()
            .required("write root commit tree");
        let head_before = {
            let head = repository
                .find_reference("HEAD")
                .required("read unborn root commit HEAD");
            (
                head.name()
                    .required("read unborn root commit HEAD name")
                    .to_owned(),
                head.target(),
            )
        };
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let author = GitSignature {
            name: "Root Author".to_owned(),
            email: "root-author@example.invalid".to_owned(),
            timestamp_seconds: 1_700_000_001,
            offset_minutes: -300,
        };
        let committer = GitSignature {
            name: "Root Committer".to_owned(),
            email: "root-committer@example.invalid".to_owned(),
            timestamp_seconds: 1_700_000_002,
            offset_minutes: 60,
        };

        let oid = discovered
            .commit_object(tree_id, &[], "root commit", &author, &committer)
            .required("create root commit object");
        let commit = repository
            .find_commit(oid)
            .required("read root commit object");

        assert_eq!(commit.tree_id(), tree_id);
        assert_eq!(commit.parent_count(), 0);
        assert_eq!(
            commit.message().required("read root commit message"),
            "root commit"
        );
        assert_eq!(
            commit.author().name().required("read root author name"),
            author.name
        );
        assert_eq!(
            commit
                .committer()
                .name()
                .required("read root committer name"),
            committer.name
        );
        let head_after = repository
            .find_reference("HEAD")
            .required("read unchanged root commit HEAD");
        assert_eq!(
            head_after
                .name()
                .required("read unchanged root commit HEAD name"),
            head_before.0
        );
        assert_eq!(head_after.target(), head_before.1);
    }

    #[test]
    fn commit_object_preserves_ordered_parents_and_explicit_metadata() {
        let (test_repository, repository) = committed_test_repository("commit-object-parent");
        let tree_id = repository
            .head()
            .required("read parent commit HEAD")
            .peel_to_commit()
            .required("read parent commit")
            .tree_id();
        let tree = repository
            .find_tree(tree_id)
            .required("find parent commit tree");
        let parent_signature =
            Signature::now("Parent", "parent@example.invalid").required("create parent signature");
        let first_parent = repository
            .commit(
                None,
                &parent_signature,
                &parent_signature,
                "first parent",
                &tree,
                &[],
            )
            .required("create first parent object");
        let second_parent = repository
            .commit(
                None,
                &parent_signature,
                &parent_signature,
                "second parent",
                &tree,
                &[],
            )
            .required("create second parent object");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let author = GitSignature {
            name: "Explicit Author".to_owned(),
            email: "explicit-author@example.invalid".to_owned(),
            timestamp_seconds: 1_701_234_567,
            offset_minutes: 330,
        };
        let committer = GitSignature {
            name: "Explicit Committer".to_owned(),
            email: "explicit-committer@example.invalid".to_owned(),
            timestamp_seconds: 1_701_234_890,
            offset_minutes: -480,
        };

        let oid = discovered
            .commit_object(
                tree_id,
                &[first_parent, second_parent],
                "explicit parent commit",
                &author,
                &committer,
            )
            .required("create parent commit object");
        let commit = repository
            .find_commit(oid)
            .required("read parent commit object");

        assert_eq!(
            commit.parent_ids().collect::<Vec<_>>(),
            vec![first_parent, second_parent]
        );
        assert_eq!(commit.tree_id(), tree_id);
        assert_eq!(
            commit.message().required("read parent commit message"),
            "explicit parent commit"
        );
        let actual_author = commit.author();
        assert_eq!(
            actual_author.name().required("read explicit author name"),
            author.name
        );
        assert_eq!(
            actual_author.email().required("read explicit author email"),
            author.email
        );
        assert_eq!(actual_author.when().seconds(), author.timestamp_seconds);
        assert_eq!(actual_author.when().offset_minutes(), author.offset_minutes);
        let actual_committer = commit.committer();
        assert_eq!(
            actual_committer
                .name()
                .required("read explicit committer name"),
            committer.name
        );
        assert_eq!(
            actual_committer
                .email()
                .required("read explicit committer email"),
            committer.email
        );
        assert_eq!(
            actual_committer.when().seconds(),
            committer.timestamp_seconds
        );
        assert_eq!(
            actual_committer.when().offset_minutes(),
            committer.offset_minutes
        );
        drop(actual_author);
        drop(actual_committer);
        drop(commit);
        drop(tree);
        drop(repository);
    }

    #[test]
    fn commit_object_rejects_invalid_tree_parent_and_signature_inputs() {
        let (test_repository, repository) = committed_test_repository("commit-object-invalid");
        let tree_id = repository
            .head()
            .required("read invalid commit-object HEAD")
            .peel_to_commit()
            .required("read invalid commit-object commit")
            .tree_id();
        let blob_id = repository
            .blob(b"not a tree or commit")
            .required("create invalid commit-object blob");
        let missing = Oid::from_str("0000000000000000000000000000000000000000")
            .required("create missing commit-object ID");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let signature = GitSignature {
            name: "Commit Object Test".to_owned(),
            email: "commit-object@example.invalid".to_owned(),
            timestamp_seconds: 1_700_000_000,
            offset_minutes: 0,
        };

        let invalid_tree = discovered
            .commit_object(blob_id, &[], "invalid tree", &signature, &signature)
            .required_err("non-tree commit-object input must fail");
        assert!(matches!(
            invalid_tree,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitTree"
        ));

        let missing_parent = discovered
            .commit_object(
                tree_id,
                &[missing],
                "missing parent",
                &signature,
                &signature,
            )
            .required_err("missing commit-object parent must fail");
        assert!(matches!(
            missing_parent,
            GitRepositoryError::Reference(details) if details.code == "NotFound"
        ));

        let invalid_parent = discovered
            .commit_object(
                tree_id,
                &[blob_id],
                "invalid parent",
                &signature,
                &signature,
            )
            .required_err("non-commit parent must fail");
        assert!(matches!(
            invalid_parent,
            GitRepositoryError::Reference(details) if details.code == "InvalidCommitParent"
        ));

        let invalid_signature = GitSignature {
            name: String::new(),
            ..signature.clone()
        };
        let signature_error = discovered
            .commit_object(
                tree_id,
                &[],
                "invalid signature",
                &invalid_signature,
                &signature,
            )
            .required_err("invalid commit-object signature must fail");
        assert!(matches!(signature_error, GitRepositoryError::Reference(_)));
        drop(repository);
    }

    #[test]
    fn commit_object_does_not_mutate_existing_references_or_head() {
        let (test_repository, repository) = committed_test_repository("commit-object-refs");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let before_references = discovered
            .list_references("refs/")
            .required("list references before commit-object write");
        let before_head = {
            let head = repository
                .head()
                .required("read commit-object reference HEAD");
            (
                head.name()
                    .required("read commit-object reference HEAD name")
                    .to_owned(),
                head.target()
                    .required("read commit-object reference HEAD target"),
            )
        };
        let tree_id = repository
            .find_commit(before_head.1)
            .required("read commit-object reference parent")
            .tree_id();
        let signature = GitSignature {
            name: "Reference Test".to_owned(),
            email: "reference-test@example.invalid".to_owned(),
            timestamp_seconds: 1_700_000_100,
            offset_minutes: 0,
        };

        let oid = discovered
            .commit_object(
                tree_id,
                &[before_head.1],
                "reference-preserving commit",
                &signature,
                &signature,
            )
            .required("create reference-preserving commit object");

        assert!(repository.find_commit(oid).is_ok());
        assert_eq!(
            discovered
                .list_references("refs/")
                .required("list references after commit-object write"),
            before_references
        );
        let after_head = repository
            .head()
            .required("read unchanged commit-object reference HEAD");
        assert_eq!(
            after_head
                .name()
                .required("read unchanged commit-object reference HEAD name"),
            before_head.0
        );
        assert_eq!(
            after_head
                .target()
                .required("read unchanged commit-object reference HEAD target"),
            before_head.1
        );
        assert_eq!(discovered.info().head, Some(before_head.1.to_string()));
        drop(after_head);
        drop(repository);
    }

    #[test]
    fn refuses_to_roll_back_after_an_intervening_stage() {
        let (test_repository, repository) = committed_test_repository("stage-drift");
        commit_file(&repository, "tracked.txt", "before");
        fs::write(test_repository.path().join("tracked.txt"), "first")
            .required("write first test modification");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let first_rollback = discovered
            .stage_path(Path::new("tracked.txt"))
            .required("stage first modification");
        fs::write(test_repository.path().join("tracked.txt"), "second")
            .required("write second test modification");
        let second_rollback = discovered
            .stage_path(Path::new("tracked.txt"))
            .required("stage second modification");
        let second_entry_id = second_rollback.expected_entry.id;

        let error = discovered
            .rollback_stage(first_rollback)
            .required_err("intervening stage must block rollback");

        assert!(matches!(
            error,
            GitRepositoryError::Rollback(details) if details.code == "RollbackConflict"
        ));
        let current_entry = discovered
            ._repository
            .index()
            .required("read current test index")
            .get_path(Path::new("tracked.txt"), 0)
            .required("second staged entry remains present");
        assert_eq!(current_entry.id, second_entry_id);
        drop(repository);
    }

    #[test]
    fn failed_stage_returns_an_index_error_without_a_rollback_token() {
        let (test_repository, repository) = committed_test_repository("stage-failed");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let result = discovered.stage_path(Path::new("missing.txt"));

        assert!(matches!(result, Err(GitRepositoryError::Index(_))));
        assert!(discovered
            .worktree_status()
            .required("read status after failed stage")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn index_listing_returns_staged_entries_sorted_with_metadata() {
        let (test_repository, repository) = committed_test_repository("index-listing-order");
        fs::create_dir_all(test_repository.path().join("nested"))
            .required("create nested index-listing directory");
        fs::write(test_repository.path().join("z.txt"), "z").required("write z index-listing file");
        fs::write(test_repository.path().join("nested").join("a.txt"), "a")
            .required("write nested index-listing file");
        let mut index = repository.index().required("read index-listing index");
        index
            .add_path(Path::new("z.txt"))
            .required("stage z index-listing file");
        index
            .add_path(Path::new("nested/a.txt"))
            .required("stage nested index-listing file");
        index.write().required("write index-listing index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .list_index_entries()
            .required("list index entries");

        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            vec!["nested/a.txt", "z.txt"]
        );
        assert_eq!(
            entries,
            vec![
                GitIndexEntry {
                    path: "nested/a.txt".to_owned(),
                    oid: repository
                        .blob(b"a")
                        .required("create expected nested index blob"),
                    mode: 0o100644,
                    stage: 0,
                },
                GitIndexEntry {
                    path: "z.txt".to_owned(),
                    oid: repository
                        .blob(b"z")
                        .required("create expected z index blob"),
                    mode: 0o100644,
                    stage: 0,
                },
            ]
        );
        drop(repository);
    }

    #[test]
    fn index_read_tree_replaces_the_current_index() {
        let (test_repository, repository) = committed_test_repository("index-read-tree");
        fs::write(test_repository.path().join("stale.txt"), "stale")
            .required("write stale index file");
        let mut index = repository.index().required("read stale index");
        index
            .add_path(Path::new("stale.txt"))
            .required("stage stale index file");
        index.write().required("write stale index");

        let mut tree_builder = repository.treebuilder(None).required("create source tree");
        let tree_blob = repository.blob(b"tree").required("create source tree blob");
        tree_builder
            .insert("tree.txt", tree_blob, 0o100644)
            .required("add source tree entry");
        let tree_id = tree_builder.write().required("write source tree");
        drop(tree_builder);
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .read_tree(tree_id)
            .required("read tree into index");

        assert_eq!(
            discovered
                .list_index_entries()
                .required("list index after read-tree"),
            vec![GitIndexEntry {
                path: "tree.txt".to_owned(),
                oid: tree_blob,
                mode: 0o100644,
                stage: 0,
            }]
        );
        drop(repository);
    }

    #[test]
    fn index_write_tree_returns_the_current_index_tree() {
        let (test_repository, repository) = committed_test_repository("index-write-tree");
        fs::write(test_repository.path().join("written.txt"), "written")
            .required("write current index file");
        let mut index = repository.index().required("read current index");
        index
            .add_path(Path::new("written.txt"))
            .required("stage current index file");
        index.write().required("write current index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let tree_id = discovered.write_tree().required("write current index tree");
        let tree = repository
            .find_tree(tree_id)
            .required("find current index tree");

        assert_eq!(
            tree.get_path(Path::new("written.txt"))
                .required("read current index tree entry")
                .id(),
            repository
                .blob(b"written")
                .required("create expected current index blob")
        );
        drop(tree);
        drop(repository);
    }

    #[test]
    fn index_add_cacheinfo_inserts_a_typed_entry() {
        let (test_repository, repository) = committed_test_repository("index-cacheinfo");
        let blob = repository
            .blob(b"cacheinfo")
            .required("create cacheinfo blob");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .add_cacheinfo(0o100644, blob, Path::new("cacheinfo.txt"))
            .required("add cacheinfo entry");

        assert_eq!(
            discovered
                .list_index_entries()
                .required("list cacheinfo entry"),
            vec![GitIndexEntry {
                path: "cacheinfo.txt".to_owned(),
                oid: blob,
                mode: 0o100644,
                stage: 0,
            }]
        );
        drop(repository);
    }

    #[test]
    fn index_remove_path_removes_the_requested_entry() {
        let (test_repository, repository) = committed_test_repository("index-remove-path");
        commit_file(&repository, "remove.txt", "remove");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .remove_path(Path::new("remove.txt"))
            .required("remove index path");

        assert!(discovered
            .list_index_entries()
            .required("list index after remove")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn index_helpers_reject_invalid_paths_and_translate_tree_errors() {
        let (test_repository, repository) = committed_test_repository("index-invalid-input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        for path in [
            Path::new(""),
            Path::new("../outside"),
            Path::new("/absolute"),
        ] {
            let error = discovered
                .remove_path(path)
                .required_err("invalid index path must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Index(details) if details.code == "InvalidPath"
            ));
        }

        let error = discovered
            .read_tree(Oid::from_bytes(&[0; 20]).required("create missing tree oid"))
            .required_err("missing tree must fail as an index error");
        assert!(matches!(error, GitRepositoryError::Index(_)));
        drop(repository);
    }

    #[test]
    fn sparse_checkout_init_cone_sets_local_config_and_baseline_patterns() {
        let (test_repository, repository) = committed_test_repository("sparse-init");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .sparse_checkout_init_cone()
            .required("initialize cone sparse checkout");

        assert_eq!(
            discovered
                .local_config_value("core.sparseCheckout")
                .required("read sparse checkout config"),
            Some("true".to_owned())
        );
        assert_eq!(
            discovered
                .local_config_value("core.sparseCheckoutCone")
                .required("read sparse checkout cone config"),
            Some("true".to_owned())
        );
        assert_eq!(
            fs::read_to_string(repository.path().join("info").join("sparse-checkout"))
                .required("read baseline sparse checkout patterns"),
            "/*\n!/*/\n"
        );
    }

    #[test]
    fn sparse_checkout_set_cone_materializes_selected_entries_and_preserves_head() {
        let (test_repository, repository) = sparse_test_repository("sparse-set");
        let target = repository
            .head()
            .required("read sparse fixture HEAD")
            .target()
            .required("read sparse fixture target");
        let main = GitRepository::discover(test_repository.path()).required("discover main");
        let main_head = main.info().head.clone();
        let linked_path = test_repository
            .path()
            .parent()
            .required("find sparse fixture parent")
            .join("sparse-set-linked");
        if linked_path.exists() {
            fs::remove_dir_all(&linked_path).required("remove stale sparse linked worktree");
        }
        main.worktree_prune()
            .required("prune stale sparse linked worktree metadata");
        main.worktree_add_no_checkout(&linked_path, target)
            .required("create no-checkout linked worktree");
        let main_references = main
            .list_references("refs/heads")
            .required("list main references after linked worktree creation");
        let linked_repository =
            Repository::open(&linked_path).required("open no-checkout linked worktree");
        let linked = GitRepository::discover(&linked_path).required("discover linked worktree");
        let linked_head = linked.info().head.clone();

        linked
            .sparse_checkout_init_cone()
            .required("initialize linked sparse checkout");
        linked
            .sparse_checkout_set_cone(&["src"])
            .required("set linked sparse checkout");

        assert_eq!(
            fs::read_to_string(
                linked_repository
                    .path()
                    .join("info")
                    .join("sparse-checkout")
            )
            .required("read linked sparse checkout patterns"),
            "/*\n!/*/\n/src/\n"
        );
        assert!(linked_path.join("README.md").is_file());
        assert!(linked_path.join("src").join("main.rs").is_file());
        assert!(!linked_path.join("docs").exists());
        assert_eq!(linked.info().head, linked_head);
        assert_eq!(main.info().head, main_head);
        assert_eq!(
            main.list_references("refs/heads")
                .required("list main references after sparse checkout"),
            main_references
        );

        let index = linked_repository
            .index()
            .required("read linked sparse checkout index");
        let root_entry = index
            .get_path(Path::new("README.md"), 0)
            .required("read root sparse checkout entry");
        let selected_entry = index
            .get_path(Path::new("src/main.rs"), 0)
            .required("read selected sparse checkout entry");
        let excluded_entry = index
            .get_path(Path::new("docs/readme.md"), 0)
            .required("read excluded sparse checkout entry");
        assert_eq!(root_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
        assert_eq!(
            root_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0
        );
        assert_eq!(selected_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
        assert_eq!(
            selected_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0
        );
        assert_ne!(excluded_entry.flags & IndexEntryFlag::EXTENDED.bits(), 0);
        assert_ne!(
            excluded_entry.flags_extended & IndexEntryExtendedFlag::SKIP_WORKTREE.bits(),
            0
        );
        drop(index);
        drop(linked);
        drop(linked_repository);
        fs::remove_dir_all(&linked_path).required("remove sparse linked worktree");
    }

    #[test]
    fn sparse_checkout_set_cone_deduplicates_paths_in_order() {
        let (test_repository, repository) = sparse_test_repository("sparse-order");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        discovered
            .sparse_checkout_init_cone()
            .required("initialize cone sparse checkout");
        discovered
            .sparse_checkout_set_cone(&["zeta", "src", "src", "alpha"])
            .required("set ordered cone sparse checkout");

        assert_eq!(
            fs::read_to_string(repository.path().join("info").join("sparse-checkout"))
                .required("read ordered sparse checkout patterns"),
            "/*\n!/*/\n/alpha/\n/src/\n/zeta/\n"
        );
    }

    #[test]
    fn sparse_checkout_set_cone_rejects_invalid_paths_before_mutation() {
        let (test_repository, repository) = sparse_test_repository("sparse-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        discovered
            .sparse_checkout_init_cone()
            .required("initialize cone sparse checkout");
        let sparse_checkout_path = repository.path().join("info").join("sparse-checkout");
        fs::write(&sparse_checkout_path, "sentinel\n").required("write sparse checkout sentinel");
        let before_head = discovered.info().head.clone();
        let before_index = discovered
            .list_index_entries()
            .required("list index before invalid sparse checkout");
        let before_sparse_checkout =
            fs::read_to_string(&sparse_checkout_path).required("read sparse checkout sentinel");
        let invalid_paths = [
            Vec::<&str>::new(),
            vec![""],
            vec!["src/child"],
            vec!["src\\child"],
            vec!["."],
            vec![".."],
            vec!["bad\0path"],
        ];

        for paths in invalid_paths {
            let error = discovered
                .sparse_checkout_set_cone(&paths)
                .required_err("invalid sparse checkout path must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Index(details) if details.code == "InvalidPath"
            ));
            assert_eq!(
                fs::read_to_string(&sparse_checkout_path)
                    .required("read sparse checkout after rejected path"),
                before_sparse_checkout
            );
        }
        assert_eq!(discovered.info().head, before_head);
        assert_eq!(
            discovered
                .list_index_entries()
                .required("list index after invalid sparse checkout"),
            before_index
        );
    }

    #[test]
    fn index_listing_preserves_conflict_stages_in_path_order() {
        let (test_repository, repository) = committed_test_repository("index-listing-conflict");
        commit_file(&repository, "conflict.txt", "base");
        let mut index = repository.index().required("read conflict index");
        let ancestor_entry = index
            .get_path(Path::new("conflict.txt"), 0)
            .required("read conflict base entry");
        let ours_entry = index
            .get_path(Path::new("conflict.txt"), 0)
            .required("read conflict ours entry");
        let theirs_entry = index
            .get_path(Path::new("conflict.txt"), 0)
            .required("read conflict theirs entry");
        index
            .remove_path(Path::new("conflict.txt"))
            .required("remove conflict stage-zero entry");

        let mut ancestor = ancestor_entry;
        ancestor.id = repository
            .blob(b"ancestor")
            .required("create ancestor conflict blob");
        ancestor.flags = (ancestor.flags & !0x3000) | (1 << 12);
        let mut ours = ours_entry;
        ours.id = repository
            .blob(b"ours")
            .required("create ours conflict blob");
        ours.flags = (ours.flags & !0x3000) | (2 << 12);
        let mut theirs = theirs_entry;
        theirs.id = repository
            .blob(b"theirs")
            .required("create theirs conflict blob");
        theirs.flags = (theirs.flags & !0x3000) | (3 << 12);
        index.add(&theirs).required("add theirs conflict entry");
        index.add(&ancestor).required("add ancestor conflict entry");
        index.add(&ours).required("add ours conflict entry");
        index.write().required("write conflict index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let entries = discovered
            .list_index_entries()
            .required("list conflict index entries");

        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.path.as_str(), entry.stage))
                .collect::<Vec<_>>(),
            vec![
                ("conflict.txt", 1),
                ("conflict.txt", 2),
                ("conflict.txt", 3),
            ]
        );
        assert_eq!(entries[0].oid, ancestor.id);
        assert_eq!(entries[1].oid, ours.id);
        assert_eq!(entries[2].oid, theirs.id);
        drop(repository);
    }

    #[test]
    fn index_listing_returns_empty_for_an_empty_index() {
        let test_repository = TestRepository::new("index-listing-empty");
        Repository::init(test_repository.path()).required("initialize empty repository");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert!(discovered
            .list_index_entries()
            .required("list empty index")
            .is_empty());
    }

    #[test]
    fn index_listing_rejects_non_utf8_paths() {
        let (test_repository, repository) = committed_test_repository("index-listing-path");
        commit_file(&repository, "valid.txt", "valid");
        let mut index = repository.index().required("read non-UTF-8 index");
        let mut entry = index
            .get_path(Path::new("valid.txt"), 0)
            .required("read valid index entry");
        entry.path = vec![0xff];
        index
            .remove_path(Path::new("valid.txt"))
            .required("remove valid index entry");
        index.add(&entry).required("add non-UTF-8 index entry");
        index.write().required("write non-UTF-8 index");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let error = discovered
            .list_index_entries()
            .required_err("non-UTF-8 index path must fail");

        assert!(matches!(error, GitRepositoryError::NonUtf8Path));
        drop(repository);
    }

    #[test]
    fn worktree_bytes_reads_exact_bytes_returns_none_for_missing_and_rejects_invalid_paths() {
        let (test_repository, repository) = committed_test_repository("worktree-bytes");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree")
            .to_path_buf();
        fs::create_dir_all(worktree.join("nested")).required("create nested worktree directory");
        let expected = b"stored bytes\0exact".to_vec();
        fs::write(worktree.join("nested/raw.bin"), &expected).required("write raw worktree bytes");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .read_worktree_bytes(Path::new("nested/raw.bin"))
                .required("read present worktree bytes"),
            Some(expected)
        );
        assert_eq!(
            discovered
                .read_worktree_bytes(Path::new("missing.bin"))
                .required("read missing worktree bytes"),
            None
        );

        for path in [
            PathBuf::from("../outside.bin"),
            worktree.join("absolute.bin"),
            PathBuf::from("invalid\0.bin"),
        ] {
            let error = discovered
                .read_worktree_bytes(path)
                .required_err("invalid worktree bytes path must fail");
            assert!(matches!(
                error,
                GitRepositoryError::Index(details) if details.code == "InvalidPath"
            ));
        }
        drop(repository);
    }

    #[test]
    fn merge_commits_does_not_delete_a_directory_whose_tree_changed() {
        let (test_repository, repository) = committed_test_repository("merge-directory-tree");
        let worktree = repository
            .workdir()
            .required("test repository has a worktree")
            .to_path_buf();
        fs::create_dir_all(worktree.join(".github")).required("create nested git directory");
        commit_file(&repository, ".github/keep.txt", "base\n");
        commit_file(&repository, "note.txt", "base\n");
        let base = repository
            .head()
            .required("read base HEAD")
            .peel_to_commit()
            .required("find base commit")
            .id();
        repository
            .branch(
                "incoming",
                &repository
                    .head()
                    .required("read branch HEAD")
                    .peel_to_commit()
                    .required("find branch commit"),
                false,
            )
            .required("create incoming branch");
        commit_file(&repository, ".github/keep.txt", "ours\n");
        let ours = repository
            .head()
            .required("read ours HEAD")
            .peel_to_commit()
            .required("find ours commit")
            .id();
        repository
            .set_head("refs/heads/incoming")
            .required("switch to incoming");
        repository
            .checkout_head(Some(CheckoutBuilder::default().force()))
            .required("checkout incoming");
        commit_file(&repository, "note.txt", "theirs\n");
        let theirs = repository
            .head()
            .required("read theirs HEAD")
            .peel_to_commit()
            .required("find theirs commit")
            .id();
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let result = discovered
            .merge_commits(base, ours, theirs)
            .required("merge commits with a changed directory tree");

        assert!(
            result.writes.iter().all(|write| write.path != ".github"),
            "a changed directory tree must not become a delete write"
        );
        assert!(result.touched_paths.iter().all(|path| path != ".github"));
        assert!(result.writes.iter().any(|write| {
            write.path == ".github/keep.txt" && write.bytes.as_deref() == Some(b"ours\n")
        }));
        assert!(result
            .writes
            .iter()
            .any(|write| write.path == "note.txt" && write.bytes.as_deref() == Some(b"theirs\n")));
        drop(repository);
    }
}

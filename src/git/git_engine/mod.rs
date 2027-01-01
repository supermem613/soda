use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

#[path = "ssh_transport.rs"]
mod ssh_transport;

use crate::checkout_form::{
    convert_checkout_form, AutoCrlfPolicy, CheckoutEncoding, CheckoutEolAttr, CheckoutEolInputs,
    CheckoutFormEol, CheckoutFormError, CheckoutFormPolicy, CheckoutTextAttr, CoreEolPolicy,
    WorktreeEolMode,
};
use git2::{
    build::CheckoutBuilder, AttrCheckFlags, AttrValue, Cred, CredentialType, DiffOptions,
    Direction, ErrorCode, FetchOptions, MergeOptions, ObjectFormat as LibgitObjectFormat, Oid,
    PushOptions, Reference, RemoteCallbacks, Repository, RepositoryInitOptions,
    RepositoryState as LibgitRepositoryState, ResetType, Signature, Sort, Status as LibgitStatus,
    StatusOptions, Time,
};
use gix_config::AsBStr;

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
    let relative = lexical_rel_repo_path(abs_path, repo_root);
    #[cfg(windows)]
    if abs_path.is_absolute()
        && repo_root.is_absolute()
        && (relative == ".." || relative.starts_with("../"))
    {
        let canonical_abs = crate::workspace_paths::canonical_existing_path(abs_path);
        let canonical_root = crate::workspace_paths::canonical_existing_path(repo_root);
        let resolved = lexical_rel_repo_path(&canonical_abs, &canonical_root);
        if resolved != ".." && !resolved.starts_with("../") {
            return resolved;
        }
    }
    relative
}

fn lexical_rel_repo_path(abs_path: &Path, repo_root: &Path) -> String {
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

/// Git lists an untracked nested repository as one directory entry with a trailing slash.
/// Soda must not open, show, or remove its contents.
/// WHY: Commands that overwrite the worktree must still see the entry, so the shared status
/// and diff scans keep it. Callers that read files skip it, and callers that write files use
/// `changes_blocking_update`.
pub(crate) fn is_nested_repository_entry(path: &str) -> bool {
    path.ends_with('/')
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
        "{path}: Git index state is {issue}. Inspect staged content before changing the index; sd doctor fix preserves staged changes."
    )
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct GitWorktreeInfo {
    pub path: PathBuf,
    pub head: Option<Oid>,
    pub branch: Option<String>,
    pub detached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrunableGitWorktree {
    pub name: String,
    pub admin_dir: PathBuf,
    pub worktree_path: PathBuf,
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

#[derive(Debug)]
pub(crate) struct GitFileHistoryRevision {
    pub commit: GitCommit,
    pub diff: String,
}

#[derive(Clone)]
struct FileHistorySelection {
    path: String,
    ranges: Option<Vec<std::ops::Range<usize>>>,
}

struct FileHistoryParent {
    oid: Option<Oid>,
    selections: Vec<FileHistorySelection>,
    changed: bool,
    patches: Vec<String>,
}

struct FileHistoryHunk {
    old: std::ops::Range<usize>,
    new: std::ops::Range<usize>,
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
    pub mine: GitMergeSide,
    pub other: GitMergeSide,
    pub marker_bytes: Vec<u8>,
}

impl GitMergeConflict {
    /// A replay puts your commit on top of the other work, so Git gives your commit second.
    pub(crate) fn swap_sides(&mut self) {
        std::mem::swap(&mut self.mine, &mut self.other);
        self.marker_bytes =
            helpers::merge_marker_bytes(self.mine.bytes.as_deref(), self.other.bytes.as_deref());
    }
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
    SshProvider,
}

impl fmt::Display for GitAuthenticationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Provider => write!(formatter, "credential provider rejected the request"),
            Self::SshProvider => write!(formatter, "SSH authentication credentials were rejected"),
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
    SshAgent {
        username: String,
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
            Self::SshAgent { username } => formatter
                .debug_struct("SshAgent")
                .field("username", username)
                .finish(),
        }
    }
}

pub struct GitCredentialProvider {
    callback: Box<GitCredentialCallback>,
    ssh_transport: Option<ssh_transport::SshTransport>,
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
            ssh_transport: None,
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
        (self.callback)(url, username, allowed_types).map_err(|error| GitErrorDetails {
            code: match error {
                GitAuthenticationError::Provider => "CredentialProvider",
                GitAuthenticationError::SshProvider => "SshCredentialProvider",
            }
            .to_owned(),
            message: error.to_string(),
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
            Self::SshAgent { username } => Cred::ssh_key_from_agent(username),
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
    Init(GitErrorDetails),
    Head(GitErrorDetails),
    Status(GitErrorDetails),
    Index(GitErrorDetails),
    Rollback(GitErrorDetails),
    Reference(GitErrorDetails),
    Remote(GitErrorDetails),
    Authentication(GitErrorDetails),
    Config(GitErrorDetails),
    Attributes(GitErrorDetails),
    Checkout(GitErrorDetails),
    CheckoutForm(CheckoutFormError),
    InvalidInput(GitErrorDetails),
    NonUtf8Path,
    UnsupportedObjectFormat { format: ObjectFormat },
}

impl GitRepositoryError {
    pub(crate) fn is_missing_reference(&self) -> bool {
        matches!(self, Self::Reference(details) if details.code == "NotFound")
    }

    pub(crate) fn is_missing_remote_branch(&self) -> bool {
        matches!(self, Self::Remote(details) if details.code == "RemoteBranchNotFound")
    }

    pub(crate) fn recovery_hint(&self) -> Option<String> {
        let Self::Discover(error) = self else {
            return None;
        };
        if error.code != "Owner" {
            return None;
        }
        // The rejected path can be Git metadata rather than the safe.directory key.
        let path = error
            .message
            .strip_prefix("repository path '")
            .and_then(|path| path.strip_suffix("' is not owned by current user"));
        let target = path.map_or_else(
            || "its exact repository path".to_owned(),
            |path| format!("'{path}'"),
        );
        Some(format!(
            "Verify the repository owner. If you trust this repository, add {target} to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry."
        ))
    }
}

impl fmt::Display for GitRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discover(error) => {
                write!(formatter, "could not discover repository: {error}")?;
                if let Some(hint) = self.recovery_hint() {
                    write!(formatter, ". {hint}")?;
                }
                Ok(())
            }
            Self::Init(error) => write!(formatter, "could not initialize repository: {error}"),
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
            Self::Checkout(error) => {
                write!(formatter, "could not check out worktree: {error}")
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
        #[cfg(windows)]
        let (repo_root, cases) = (
            Path::new(r"C:\workspace\repo"),
            [
                (r"C:\workspace\repo", ""),
                (r"C:\workspace\repo\file.ts", "file.ts"),
                (
                    r"C:\workspace\repo\src\generated\file.ts",
                    "src/generated/file.ts",
                ),
                (r"C:\workspace\sibling\file.ts", "../sibling/file.ts"),
                (r"C:\outside\file.ts", "../../outside/file.ts"),
            ],
        );
        #[cfg(not(windows))]
        let (repo_root, cases) = (
            Path::new("/workspace/repo"),
            [
                ("/workspace/repo", ""),
                ("/workspace/repo/file.ts", "file.ts"),
                (
                    "/workspace/repo/src/generated/file.ts",
                    "src/generated/file.ts",
                ),
                ("/workspace/sibling/file.ts", "../sibling/file.ts"),
                ("/outside/file.ts", "../../outside/file.ts"),
            ],
        );

        for (path, expected) in cases {
            assert_eq!(rel_repo_path(Path::new(path), repo_root), expected);
        }
    }

    #[test]
    fn materialization_blocker_flags_regular_file_before_gitlink_directory() {
        use crate::test_support::Required;
        let dir = std::env::temp_dir().join(format!(
            "soda-materialization-blocker-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).required("create temp dir");
        std::fs::write(dir.join("slot"), b"old slot\n").required("write regular slot");
        let blocker = super::materialization_blocker(&dir, Path::new("slot"), 0o160000)
            .required("check blocker");
        assert_eq!(blocker, Some(std::path::PathBuf::from("slot")));
        std::fs::remove_dir_all(&dir).required("cleanup temp dir");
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

#[derive(Debug, Eq, PartialEq)]
enum CheckoutSelection {
    Selected,
    NotSelected,
}

struct CheckoutConversion {
    ident: bool,
    eol: gix_filter::eol::AttributesDigest,
    eol_config: gix_filter::eol::Configuration,
    encoding: Option<CheckoutEncoding>,
    driver: Option<crate::checkout_filter::Driver>,
}

struct CheckoutLeaf {
    entry: git2::IndexEntry,
    path: PathBuf,
    conversion: Option<CheckoutConversion>,
}

fn materialization_options(path: &Path) -> CheckoutBuilder<'_> {
    let mut options = CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(false)
        .refresh(false)
        .disable_pathspec_match(true)
        .path(path);
    options
}

fn materialization_selection(
    repository: &Repository,
    target: &mut git2::Index,
    path: &Path,
) -> Result<CheckoutSelection, GitRepositoryError> {
    let mut selection = CheckoutSelection::NotSelected;
    let mut options = materialization_options(path);
    options
        .notify_on(git2::CheckoutNotificationType::UPDATED)
        .notify(|_, _, _, _, _| {
            selection = CheckoutSelection::Selected;
            false
        });
    repository
        .checkout_index(Some(target), Some(&mut options))
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    drop(options);
    // git2 maps positive callback cancellation to Ok, not checkout completion.
    Ok(selection)
}

pub(super) fn scope_matches_set(
    path: &Path,
    exact_scopes: &std::collections::HashSet<&Path>,
) -> bool {
    let mut cursor = Some(path);
    while let Some(current) = cursor {
        if exact_scopes.contains(current) {
            return true;
        }
        cursor = current.parent();
    }
    false
}

fn materialization_batch_selection(
    repository: &Repository,
    target: &mut git2::Index,
    scope: &Path,
) -> Result<BTreeSet<PathBuf>, GitRepositoryError> {
    materialization_batch_selection_scopes(repository, target, &[scope])
}

fn materialization_batch_selection_scopes(
    repository: &Repository,
    target: &mut git2::Index,
    scopes: &[&Path],
) -> Result<BTreeSet<PathBuf>, GitRepositoryError> {
    let mut selected = BTreeSet::new();
    let mut missing_path = false;
    let mut options = CheckoutBuilder::new();
    options
        .force()
        .disable_filters(true)
        .update_index(false)
        .refresh(false)
        .disable_pathspec_match(true)
        .dry_run_with_notifications();
    let full_scope = scopes.is_empty() || scopes.iter().any(|scope| scope.as_os_str().is_empty());
    let exact_scopes: std::collections::HashSet<&Path> = if full_scope {
        std::collections::HashSet::new()
    } else {
        scopes.iter().copied().collect()
    };
    let mut has_paths = false;
    for entry in target.iter() {
        let path = materialization_path(&entry)?;
        if full_scope || scope_matches_set(&path, &exact_scopes) {
            options.path(path);
            has_paths = true;
        }
    }
    if !has_paths {
        return Ok(selected);
    }
    options
        .notify_on(git2::CheckoutNotificationType::UPDATED)
        .notify(|_, path, _, _, _| match path {
            Some(path) => {
                selected.insert(path.to_path_buf());
                true
            }
            None => {
                missing_path = true;
                false
            }
        });
    repository
        .checkout_index(Some(target), Some(&mut options))
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    drop(options);
    if missing_path {
        return Err(index_input_error(
            "native checkout notification has no path",
        ));
    }
    Ok(selected)
}

fn materialization_scratch(
    target: &git2::Index,
    excluded: Option<&Path>,
) -> Result<git2::Index, GitRepositoryError> {
    let mut scratch =
        git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    for entry in target.iter() {
        let path = materialization_path(&entry)?;
        if excluded.is_some_and(|excluded| path.starts_with(excluded)) {
            continue;
        }
        scratch
            .add(&entry)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    }
    Ok(scratch)
}

fn materialization_path(entry: &git2::IndexEntry) -> Result<PathBuf, GitRepositoryError> {
    let path = std::str::from_utf8(&entry.path).map_err(|_| GitRepositoryError::NonUtf8Path)?;
    let path = PathBuf::from(path);
    validate_repository_relative_path(&path)?;
    Ok(path)
}

#[cfg(test)]
fn materialization_prepare(
    repository: &Repository,
    target: &git2::Index,
    root: &Path,
    path: &Path,
) -> Result<(), GitRepositoryError> {
    let mut removal = materialization_scratch(target, Some(path))?;
    let preparation = open_native_repository(repository.path())
        .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
    let odb = preparation
        .odb()
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    let _memory = odb
        .add_new_mempack_backend(3)
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    // Tree checkout retains the original index's native gitlink-removal semantics.
    let tree_id = removal
        .write_tree_to(&preparation)
        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
    let tree = preparation
        .find_tree(tree_id)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    materialization_remove(&preparation, &tree, root, path)
}

fn materialization_remove(
    preparation: &Repository,
    tree: &git2::Tree<'_>,
    root: &Path,
    path: &Path,
) -> Result<(), GitRepositoryError> {
    let mut options = materialization_options(path);
    options.remove_untracked(true);
    preparation
        .checkout_tree(tree.as_object(), Some(&mut options))
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
    match std::fs::symlink_metadata(root.join(path)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(worktree_file_error(path, error)),
        Ok(_) => Err(GitRepositoryError::Head(GitErrorDetails {
            code: "CheckoutPreparation".to_owned(),
            message: format!("native checkout did not remove {}", path.display()),
        })),
    }
}

fn materialization_blocker(
    root: &Path,
    path: &Path,
    target_mode: u32,
) -> Result<Option<PathBuf>, GitRepositoryError> {
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component);
        match std::fs::symlink_metadata(root.join(&prefix)) {
            Ok(metadata) => {
                let blocked = if prefix == path {
                    metadata.is_dir() != (target_mode == 0o160000)
                } else {
                    !metadata.is_dir()
                };
                if blocked {
                    return Ok(Some(prefix));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(worktree_file_error(&prefix, error)),
        }
    }
    Ok(None)
}

impl CheckoutConversion {
    #[cfg(test)]
    fn apply(
        &self,
        root: &Path,
        path: &Path,
        canonical: Oid,
        input: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let mut pool = crate::checkout_filter::FilterSessionPool::new();
        let output = self.apply_with_pool(root, path, canonical, input, &mut pool)?;
        pool.finish().map_err(GitRepositoryError::CheckoutForm)?;
        Ok(output)
    }

    fn apply_with_pool(
        &self,
        root: &Path,
        path: &Path,
        canonical: Oid,
        input: &[u8],
        filter_pool: &mut crate::checkout_filter::FilterSessionPool,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let mut bytes = if self.ident {
            let mut bytes = Vec::new();
            let mut remaining = input;
            // gix's ident expansion omits Git's space before the closing dollar.
            let expansion = format!("$Id: {canonical} $");
            while let Some(position) = remaining.windows(b"$Id$".len()).position(|v| v == b"$Id$") {
                bytes.extend_from_slice(&remaining[..position]);
                bytes.extend_from_slice(expansion.as_bytes());
                remaining = &remaining[position + b"$Id$".len()..];
            }
            bytes.extend_from_slice(remaining);
            bytes
        } else {
            input.to_vec()
        };
        convert_checkout_eol(&mut bytes, self.eol, self.eol_config)?;
        if let Some(encoding) = self.encoding {
            let policy =
                CheckoutFormPolicy::with_encoding(Some(encoding), CheckoutFormPolicy::Preserve);
            match convert_checkout_form(&bytes, &policy) {
                Ok(encoded) => bytes = encoded,
                Err(CheckoutFormError::MalformedWorkingTreeEncoding { encoding, .. }) => {
                    crate::checkout_filter::report_diagnostic(
                        format!(
                            "error: failed to encode '{}' from UTF-8 to {encoding}\n",
                            path.display()
                        )
                        .as_bytes(),
                    )
                    .map_err(|reason| {
                        GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed {
                            filter: "working-tree-encoding".to_owned(),
                            operation: "smudge".to_owned(),
                            reason,
                        })
                    })?;
                }
                Err(error) => return Err(GitRepositoryError::CheckoutForm(error)),
            }
        }
        match &self.driver {
            Some(driver) => filter_pool
                .apply(
                    driver,
                    root,
                    path,
                    &bytes,
                    gix_filter::driver::Operation::Smudge,
                )
                .map_err(GitRepositoryError::CheckoutForm),
            None => Ok(bytes),
        }
    }
}

fn configure_windows_longpaths_defaults(repository: &Repository) -> Result<(), git2::Error> {
    #[cfg(windows)]
    {
        let mut config = repository.config()?;
        // Attach a lowest-precedence read-only fallback so pre-existing Windows repositories
        // handle >260-character paths without mutating .git/config, while honoring any explicit
        // core.longpaths setting in local, worktree, global, system, or programdata config.
        config.add_default_entries(&[("core.longpaths", "true")])?;
    }
    #[cfg(not(windows))]
    {
        let _ = repository;
    }
    Ok(())
}

pub(crate) fn open_native_repository<P: AsRef<Path>>(path: P) -> Result<Repository, git2::Error> {
    let _sample = crate::perf::sample("git:open");
    let repository = Repository::open(path)?;
    configure_windows_longpaths_defaults(&repository)?;
    Ok(repository)
}

pub(crate) fn discover_native_repository<P: AsRef<Path>>(
    path: P,
) -> Result<Repository, git2::Error> {
    let _sample = crate::perf::sample("git:open");
    // `Repository::discover` finds the repository and then searches for it again to open it.
    let repository = Repository::open_ext(
        path,
        git2::RepositoryOpenFlags::CROSS_FS,
        std::iter::empty::<&std::ffi::OsStr>(),
    )?;
    configure_windows_longpaths_defaults(&repository)?;
    Ok(repository)
}

pub(crate) fn resolve_initial_branch_name(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|value| {
            !value.is_empty() && Reference::is_valid_name(&format!("refs/heads/{value}"))
        })
        .unwrap_or("main")
        .to_owned()
}

fn default_initial_branch() -> String {
    let configured = git2::Config::open_default()
        .ok()
        .and_then(|config| config.get_string("init.defaultBranch").ok());
    resolve_initial_branch_name(configured.as_deref())
}

impl GitRepository {
    pub fn discover<P: AsRef<Path>>(path: P) -> Result<Self, GitRepositoryError> {
        let repository = discover_native_repository(path)
            .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
        Self::from_native_repository(repository)
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self, GitRepositoryError> {
        let repository = open_native_repository(path)
            .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
        Self::from_native_repository(repository)
    }

    pub fn init<P: AsRef<Path>>(path: P) -> Result<Self, GitRepositoryError> {
        let initial_head = default_initial_branch();
        let mut options = RepositoryInitOptions::new();
        options
            .bare(false)
            .mkdir(true)
            .mkpath(true)
            .initial_head(&initial_head);
        let repository = Repository::init_opts(path.as_ref(), &options)
            .map_err(|error| GitRepositoryError::Init(error_details(error)))?;
        #[cfg(windows)]
        configure_windows_longpaths_for_new_repository(&repository)?;
        configure_windows_longpaths_defaults(&repository)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        Self::from_native_repository(repository)
    }

    fn from_native_repository(repository: Repository) -> Result<Self, GitRepositoryError> {
        let sample = crate::perf::sample("git:read-format");
        // The repository already holds its parsed local config.
        let configured_object_format = match repository
            .config()
            .and_then(|config| config.open_level(git2::ConfigLevel::Local))
            .and_then(|config| config.get_string("extensions.objectFormat"))
        {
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
        drop(sample);
        let _sample = crate::perf::sample("git:read-head");
        let (head, head_name, detached) = Self::read_head_info(&repository)?;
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

    fn read_head_info(
        repository: &Repository,
    ) -> Result<(Option<String>, Option<String>, bool), GitRepositoryError> {
        match repository.head() {
            Ok(reference) => {
                let name = reference_name(&reference)?;
                // `head` resolves a branch, so only a detached HEAD keeps the name HEAD.
                let detached = name == "HEAD"
                    && repository
                        .head_detached()
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                Ok((
                    reference.target().map(|oid| oid.to_string()),
                    (!detached).then_some(name),
                    detached,
                ))
            }
            Err(error) if error.code() == ErrorCode::UnbornBranch => {
                let head_reference = repository
                    .find_reference("HEAD")
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                Ok((
                    None,
                    head_reference
                        .symbolic_target()
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?
                        .map(str::to_owned),
                    false,
                ))
            }
            Err(error) => Err(GitRepositoryError::Head(error_details(error))),
        }
    }

    /// Reads the current commit and branch. `info` keeps the values from when the repository was
    /// opened, so it is stale after this process moves HEAD.
    pub(crate) fn current_head(
        &self,
    ) -> Result<(Option<String>, Option<String>), GitRepositoryError> {
        let (head, head_name, _) = Self::read_head_info(&self._repository)?;
        Ok((head, head_name))
    }

    fn refresh_head_info(&mut self) -> Result<(), GitRepositoryError> {
        let (head, head_name, detached) = Self::read_head_info(&self._repository)?;
        self.info.head = head;
        self.info.head_name = head_name;
        self.info.detached = detached;
        self.info.state = map_repository_state(self._repository.state());
        Ok(())
    }

    pub fn info(&self) -> &RepositoryInfo {
        &self.info
    }

    pub(crate) fn native_repository(&self) -> &Repository {
        &self._repository
    }

    pub fn clone_repository<P: AsRef<Path>>(
        url: &str,
        destination: P,
    ) -> Result<Self, GitRepositoryError> {
        Self::clone_repository_with_options(url, destination, None, None)
    }

    pub(crate) fn clone_repository_with_options<P: AsRef<Path>>(
        url: &str,
        destination: P,
        branch: Option<&str>,
        depth: Option<i32>,
    ) -> Result<Self, GitRepositoryError> {
        let provider = if is_https_remote_url(url) {
            let config = git2::Config::open_default()
                .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
            Some(git_config_credential_provider(config))
        } else {
            None
        };
        Self::clone_repository_authenticated_with_options(url, destination, provider, branch, depth)
    }

    #[cfg(test)]
    pub(crate) fn clone_repository_authenticated<P: AsRef<Path>>(
        url: &str,
        destination: P,
        provider: Option<GitCredentialProvider>,
    ) -> Result<Self, GitRepositoryError> {
        Self::clone_repository_authenticated_with_options(url, destination, provider, None, None)
    }

    #[cfg(test)]
    pub(crate) fn clone_repository_authenticated_on_branch_for_test<P: AsRef<Path>>(
        url: &str,
        destination: P,
        provider: Option<GitCredentialProvider>,
        branch: Option<&str>,
    ) -> Result<Self, GitRepositoryError> {
        Self::clone_repository_authenticated_with_options(url, destination, provider, branch, None)
    }

    fn clone_repository_authenticated_with_options<P: AsRef<Path>>(
        url: &str,
        destination: P,
        provider: Option<GitCredentialProvider>,
        branch: Option<&str>,
        depth: Option<i32>,
    ) -> Result<Self, GitRepositoryError> {
        Self::clone_repository_authenticated_with_options_and_hook(
            url,
            destination,
            provider,
            branch,
            depth,
            || {},
        )
    }

    fn clone_repository_authenticated_with_options_and_hook<P: AsRef<Path>, F: FnOnce()>(
        url: &str,
        destination: P,
        provider: Option<GitCredentialProvider>,
        branch: Option<&str>,
        depth: Option<i32>,
        after_preflight: F,
    ) -> Result<Self, GitRepositoryError> {
        if url.trim().is_empty() {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "EmptyCloneSource".to_owned(),
                message: "clone source must not be empty".to_owned(),
            }));
        }
        let destination = destination.as_ref();
        let destination_existed = destination.exists();
        if destination_existed {
            if !destination.is_dir() {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "InvalidCloneDestination".to_owned(),
                    message: format!(
                        "clone destination '{}' exists and is not a directory",
                        destination.display()
                    ),
                }));
            }
            let mut entries = std::fs::read_dir(destination).map_err(|error| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "CloneDestinationRead".to_owned(),
                    message: format!(
                        "could not inspect clone destination '{}': {error}",
                        destination.display()
                    ),
                })
            })?;
            if entries.next().is_some() {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "NonEmptyCloneDestination".to_owned(),
                    message: format!(
                        "clone destination '{}' exists and is not an empty directory",
                        destination.display()
                    ),
                }));
            }
        }

        let trace = crate::transport_trace::TransportTrace::resolve(None);
        let staging_dir = create_clone_staging_dir(destination)?;
        after_preflight();

        let clone_result =
            clone_single_branch_into(url, &staging_dir, provider, branch, depth, trace.clone());
        if let Err(error) = clone_result {
            if let Some(trace) = &trace {
                trace.operation_end("clone", Some(&error.to_string()));
            }
            cleanup_staging_dir(&staging_dir);
            return Err(error);
        }
        if let Err(error) = publish_staged_clone(&staging_dir, destination) {
            if let Some(trace) = &trace {
                trace.operation_end("clone", Some(&error.to_string()));
            }
            cleanup_staging_dir(&staging_dir);
            return Err(error);
        }
        let discovered = Self::discover(destination);
        if let Some(trace) = &trace {
            match &discovered {
                Ok(_) => trace.operation_end("clone", None),
                Err(error) => trace.operation_end("clone", Some(&error.to_string())),
            }
        }
        discovered
    }

    pub fn connect_origin(&self, url: &str) -> Result<(), GitRepositoryError> {
        let _sample = crate::perf::sample("git:write-config");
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
        self.commit_start(target)?;
        self.materialize_checkout(target, path, None)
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

    pub(crate) fn local_config_pair(
        &self,
        first_key: &str,
        second_key: &str,
    ) -> Result<(Option<String>, Option<String>), GitRepositoryError> {
        let config_path = self._repository.commondir().join("config");
        let config = git2::Config::open(&config_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let first = match config.get_string(first_key) {
            Ok(value) => Some(value),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        let second = match config.get_string(second_key) {
            Ok(value) => Some(value),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        Ok((first, second))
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
        self.checkout_form_policy_with_flags(path.as_ref(), AttrCheckFlags::default(), true)
    }

    fn checkout_form_policy_with_flags(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
        local_only: bool,
    ) -> Result<CheckoutFormPolicy, GitRepositoryError> {
        let (policy, _, _) = self.resolve_checkout_form_details(path, flags, local_only)?;
        Ok(policy)
    }

    pub(super) fn resolve_checkout_form_details(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
        local_only: bool,
    ) -> Result<(CheckoutFormPolicy, CheckoutEolInputs, Option<String>), GitRepositoryError> {
        validate_checkout_form_path(path)?;
        let attrs = read_checkout_form_attributes(&self._repository, path, flags)?;
        let (autocrlf_raw, core_eol_raw) = self.checkout_eol_config_values(local_only)?;
        let autocrlf = AutoCrlfPolicy::parse_config(autocrlf_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let core_eol = CoreEolPolicy::parse_config(core_eol_raw.as_deref())
            .map_err(GitRepositoryError::CheckoutForm)?;
        let inputs = CheckoutEolInputs {
            text: attrs.text,
            eol: attrs.eol,
            autocrlf,
            core_eol,
        };
        let policy = inputs.resolve_checkout_form_policy(attrs.encoding);
        Ok((policy, inputs, attrs.filter_name))
    }

    pub(super) fn checkout_eol_config_values(
        &self,
        local_only: bool,
    ) -> Result<(Option<String>, Option<String>), GitRepositoryError> {
        let config = if local_only {
            let source_path = self._repository.commondir().join("config");
            git2::Config::open(&source_path)
                .map_err(|error| GitRepositoryError::Config(error_details(error)))?
        } else {
            self._repository
                .config()
                .map_err(|error| GitRepositoryError::Config(error_details(error)))?
        };
        let read_optional = |key: &str| -> Result<Option<String>, GitRepositoryError> {
            match config.get_entry(key) {
                Ok(entry) if entry.has_value() => entry
                    .value()
                    .map(|value| Some(value.to_owned()))
                    .map_err(|error| GitRepositoryError::Config(error_details(error))),
                Ok(_) => Ok(None),
                Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
                Err(error) => Err(GitRepositoryError::Config(error_details(error))),
            }
        };
        Ok((read_optional("core.autocrlf")?, read_optional("core.eol")?))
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
        let Err(error) = config.set_str(key, value) else {
            return Ok(());
        };
        // libgit2 refuses to set a value that an included file also has.
        if !error.message().contains("not unique") {
            return Err(GitRepositoryError::Config(error_details(error)));
        }
        self.append_local_config_value(key, value)
    }

    /// Writes the value at the end of the config file. There it has priority over the value of an
    /// included file, and the included file stays as it is.
    pub(crate) fn append_local_config_value(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), GitRepositoryError> {
        let source_path = self._repository.commondir().join("config");
        let (section, name) = key
            .split_once('.')
            .filter(|(_, name)| !name.contains('.'))
            .ok_or_else(|| invalid_config_entry_error("entry key has a subsection"))?;
        let mut config = git2::Config::open(&source_path)
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        match config.remove_multivar(key, ".*") {
            Err(error) if error.code() != ErrorCode::NotFound => {
                return Err(GitRepositoryError::Config(error_details(error)));
            }
            _ => {}
        }
        let quoted = value.replace('\\', "\\\\").replace('"', "\\\"");
        // Git writes its config through this lock file, so another Git process cannot write now.
        let lock_path = source_path.with_file_name("config.lock");
        let mut lock = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|error| config_file_error(&lock_path, error))?;
        let written = std::fs::read(&source_path).and_then(|mut bytes| {
            bytes.extend(format!("\n[{section}]\n\t{name} = \"{quoted}\"\n").into_bytes());
            std::io::Write::write_all(&mut lock, &bytes)?;
            lock.sync_all()
        });
        drop(lock);
        written
            .and_then(|()| std::fs::rename(&lock_path, &source_path))
            .map_err(|error| {
                let _ = std::fs::remove_file(&lock_path);
                config_file_error(&source_path, error)
            })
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
}

mod checkout;
mod checkout_fast;
mod helpers;
#[cfg(test)]
pub(crate) use helpers::TestFailRefCommitGuard;
mod history_and_refs;
mod index_and_commit;
mod local_receive;
mod remotes;
mod rename_status;
mod reserved_recovery;
pub(crate) use reserved_recovery::reserved_soda_path;
mod strict_http;
mod trees_and_blobs;
mod worktrees_and_status;

pub(crate) use helpers::digest_to_hex;
use helpers::*;
pub use history_and_refs::{OutgoingCommitFile, OutgoingCommitRecord};
pub(crate) use remotes::PublicationEndpoint;
use remotes::*;
pub(crate) use trees_and_blobs::{
    CheckoutIndexFormReader, CheckoutWorktreeFormSession, WorktreeCleanSession,
};

#[cfg(test)]
pub(crate) use helpers::{TestBeforeIndexLockHookGuard, TestHttpsCertificatePinGuard};

#[cfg(test)]
mod tests;

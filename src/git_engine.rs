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
    convert_checkout_form, CheckoutEncoding, CheckoutFormEol, CheckoutFormError, CheckoutFormPolicy,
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
        let canonical_abs = crate::interlock::canonical_existing_path(abs_path);
        let canonical_root = crate::interlock::canonical_existing_path(repo_root);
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

fn materialization_batch_selection(
    repository: &Repository,
    target: &mut git2::Index,
    scope: &Path,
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
    let mut has_paths = false;
    for entry in target.iter() {
        let path = materialization_path(&entry)?;
        if path.starts_with(scope) {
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
                    metadata.is_dir() && target_mode != 0o160000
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
    fn apply(
        &self,
        root: &Path,
        path: &Path,
        canonical: Oid,
        input: &[u8],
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
            Some(driver) => driver
                .apply(root, path, &bytes, gix_filter::driver::Operation::Smudge)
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
    let repository = Repository::open(path)?;
    configure_windows_longpaths_defaults(&repository)?;
    Ok(repository)
}

pub(crate) fn discover_native_repository<P: AsRef<Path>>(
    path: P,
) -> Result<Repository, git2::Error> {
    let repository = Repository::discover(path)?;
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
                let detached = repository
                    .head_detached()
                    .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                let name = reference_name(&reference)?;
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

        let encoding = self.checkout_encoding_with_flags(path, flags)?;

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
            AttrValue::Unspecified | AttrValue::False | AttrValue::True | AttrValue::String(_) => {}
            AttrValue::Bytes(filter) => {
                return Err(malformed_checkout_attribute_bytes("filter", filter));
            }
        }

        let eol = checkout_form_attribute(&self._repository, path, "eol", flags)?;
        match eol {
            AttrValue::Unspecified => {}
            AttrValue::False => {
                return Ok(CheckoutFormPolicy::with_encoding(
                    encoding,
                    CheckoutFormPolicy::Preserve,
                ));
            }
            AttrValue::True => return Err(malformed_checkout_attribute("eol", "true")),
            AttrValue::String(eol) => match eol.to_ascii_lowercase().as_str() {
                "lf" => {
                    return Ok(CheckoutFormPolicy::with_encoding(
                        encoding,
                        CheckoutFormPolicy::Lf,
                    ));
                }
                "crlf" => {
                    return Ok(CheckoutFormPolicy::with_encoding(
                        encoding,
                        CheckoutFormPolicy::Crlf,
                    ));
                }
                _ => return Err(malformed_checkout_attribute("eol", eol)),
            },
            AttrValue::Bytes(eol) => return Err(malformed_checkout_attribute_bytes("eol", eol)),
        }

        let text = checkout_form_attribute(&self._repository, path, "text", flags)?;
        match text {
            AttrValue::Unspecified | AttrValue::True => {}
            AttrValue::False => {
                return Ok(CheckoutFormPolicy::with_encoding(
                    encoding,
                    CheckoutFormPolicy::Preserve,
                ));
            }
            AttrValue::String(text) => match text.to_ascii_lowercase().as_str() {
                "false" | "auto" | "true" => {
                    if text.eq_ignore_ascii_case("false") {
                        return Ok(CheckoutFormPolicy::with_encoding(
                            encoding,
                            CheckoutFormPolicy::Preserve,
                        ));
                    }
                }
                _ => return Err(malformed_checkout_attribute("text", text)),
            },
            AttrValue::Bytes(text) => {
                return Err(malformed_checkout_attribute_bytes("text", text));
            }
        }

        self.checkout_form_config_policy()
            .map(|policy| CheckoutFormPolicy::with_encoding(encoding, policy))
    }

    fn checkout_encoding_with_flags(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
    ) -> Result<Option<CheckoutEncoding>, GitRepositoryError> {
        let value =
            checkout_form_attribute(&self._repository, path, "working-tree-encoding", flags)?;
        match value {
            AttrValue::Unspecified | AttrValue::False => Ok(None),
            AttrValue::True => Err(GitRepositoryError::CheckoutForm(
                CheckoutFormError::UnsupportedAttribute {
                    attribute: "working-tree-encoding".to_owned(),
                    value: "true".to_owned(),
                },
            )),
            AttrValue::String(label) => {
                CheckoutEncoding::from_label(label)
                    .map(Some)
                    .ok_or_else(|| {
                        GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedAttribute {
                            attribute: "working-tree-encoding".to_owned(),
                            value: label.to_owned(),
                        })
                    })
            }
            AttrValue::Bytes(label) => Err(malformed_checkout_attribute_bytes(
                "working-tree-encoding",
                label,
            )),
        }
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
            for path in &touched_paths {
                if conflict_paths.contains(path) {
                    continue;
                }
                let has_stage_zero = merge_index.iter().any(|entry| {
                    let stage = ((entry.flags >> 12) & 0x3) as i32;
                    stage == 0
                        && std::str::from_utf8(&entry.path)
                            .is_ok_and(|entry_path| entry_path == path)
                });
                if !has_stage_zero {
                    partial_index
                        .remove_path(Path::new(path))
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
        mut provider: Option<GitCredentialProvider>,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let (scoped, ssh) =
            self.ssh_remote_repository(remote_name, Direction::Fetch, &mut provider)?;
        let repository = scoped.as_ref().unwrap_or(&self._repository);
        let mut remote = repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        fetch_remote_with_provider(
            &mut remote,
            remote_name,
            refspecs,
            provider,
            ssh.map(|ssh| ssh.trust),
            trace,
        )?;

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
        self.push_remote_authenticated_with_expectations(
            remote_name,
            refspecs,
            provider,
            None,
            None,
        )
    }

    pub fn push_remote_with_lease(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        target_ref: &str,
        expected: Oid,
    ) -> Result<(), GitRepositoryError> {
        let provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Push)?;
        self.push_remote_authenticated_with_expectations(
            remote_name,
            refspecs,
            provider,
            Some((target_ref.to_owned(), expected)),
            None,
        )
    }

    pub fn push_remote_pinned(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        target_ref: &str,
        expected_dst: Oid,
        lease: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        let provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Push)?;
        self.push_remote_authenticated_with_expectations(
            remote_name,
            refspecs,
            provider,
            lease.map(|expected| (target_ref.to_owned(), expected)),
            Some((target_ref.to_owned(), expected_dst)),
        )
    }

    fn push_remote_authenticated_with_expectations(
        &self,
        remote_name: &str,
        refspecs: &[&str],
        mut provider: Option<GitCredentialProvider>,
        lease: Option<(String, Oid)>,
        pinned_dst: Option<(String, Oid)>,
    ) -> Result<(), GitRepositoryError> {
        if remote_name.is_empty() {
            return Err(empty_remote_name_error());
        }

        let (scoped, ssh) =
            self.ssh_remote_repository(remote_name, Direction::Push, &mut provider)?;
        let repository = scoped.as_ref().unwrap_or(&self._repository);
        let mut remote = repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        push_remote_with_provider(
            &mut remote,
            remote_name,
            refspecs,
            provider,
            PushGuards { lease, pinned_dst },
            ssh.map(|ssh| ssh.trust),
            trace,
        )
    }

    fn ssh_remote_repository(
        &self,
        remote_name: &str,
        direction: Direction,
        provider: &mut Option<GitCredentialProvider>,
    ) -> Result<(Option<Repository>, Option<ssh_transport::SshTransport>), GitRepositoryError> {
        let remote = self
            ._repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let url = match direction {
            Direction::Fetch => remote.url().map(Some),
            Direction::Push => remote.pushurl().and_then(|url| match url {
                Some(url) => Ok(Some(url)),
                None => remote.url().map(Some),
            }),
        }
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let Some(url) = url.filter(|url| is_ssh_remote_url(url)) else {
            return Ok((None, None));
        };
        let ssh = match provider
            .as_mut()
            .and_then(|provider| provider.ssh_transport.take())
        {
            Some(ssh) => ssh,
            None => ssh_transport::SshTransport::resolve(url)?,
        };
        let scoped =
            ssh.repository(&self._repository, remote_name, direction == Direction::Push)?;
        Ok((Some(scoped), Some(ssh)))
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
        if let Some(url) = remote_url.filter(|url| is_ssh_remote_url(url)) {
            let ssh = ssh_transport::SshTransport::resolve(url)?;
            let mut provider = ssh.credential_provider()?;
            provider.ssh_transport = Some(ssh);
            return Ok(Some(provider));
        }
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

        let mut provider =
            self.configured_credential_provider_for_remote(remote_name, Direction::Fetch)?;
        let (scoped, ssh) =
            self.ssh_remote_repository(remote_name, Direction::Fetch, &mut provider)?;
        let repository = scoped.as_ref().unwrap_or(&self._repository);
        let mut remote = repository
            .find_remote(remote_name)
            .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
        let trace =
            crate::transport_trace::TransportTrace::resolve(self.info().worktree.as_deref());
        let remote_url = remote.url().ok().map(str::to_owned);
        if let Some(trace) = &trace {
            trace.operation_start(
                "prune",
                remote_url.as_deref(),
                Some(remote_name),
                None,
                &[],
                None,
            );
        }
        let failure = Rc::new(RefCell::new(None));
        let callbacks = authentication_callbacks(
            provider.map(|provider| Rc::new(RefCell::new(provider))),
            Rc::clone(&failure),
            ssh.map(|ssh| ssh.trust),
            trace.clone(),
        );
        let result = (|| -> Result<(), GitRepositoryError> {
            let mut connection = match remote.connect_auth(Direction::Fetch, Some(callbacks), None)
            {
                Ok(connection) => {
                    if let Some(trace) = &trace {
                        trace.connect("fetch", "ok");
                    }
                    connection
                }
                Err(error) => {
                    if let Some(trace) = &trace {
                        trace.connect("fetch", "error");
                    }
                    return map_authentication_result(Err(error), failure);
                }
            };
            map_authentication_result(connection.remote().prune(None), failure)?;
            drop(connection);
            remote
                .disconnect()
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            Ok(())
        })();
        if let Some(trace) = &trace {
            match &result {
                Ok(()) => trace.operation_end("prune", None),
                Err(error) => trace.operation_end("prune", Some(&error.to_string())),
            }
        }
        result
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

    /// Resolve a ref without loading its object, so recovery can inspect damaged object storage.
    pub fn resolve_reference_oid(&self, name: &str) -> Result<Oid, GitRepositoryError> {
        if name.is_empty() {
            return Err(empty_reference_input_error(
                "EmptyReferenceName",
                "reference name must not be empty",
            ));
        }
        self._repository.refname_to_id(name).map_err(|error| {
            if error.code() == ErrorCode::NotFound {
                missing_reference_error(name)
            } else {
                GitRepositoryError::Reference(error_details(error))
            }
        })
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

    pub(crate) fn file_history(
        &self,
        path: &str,
        limit: usize,
        search: Option<&str>,
        range: Option<std::ops::Range<usize>>,
    ) -> Result<Vec<GitFileHistoryRevision>, GitRepositoryError> {
        if search == Some("") {
            return Err(file_history_error("search text must not be empty"));
        }
        if limit == 0 {
            return Ok(Vec::new());
        }
        let head = self.head_commit()?;
        let line_mode = range.is_some();
        let mut selections = BTreeMap::from([(
            head,
            vec![FileHistorySelection {
                path: path.to_owned(),
                ranges: range.map(|range| vec![range]),
            }],
        )]);
        let mut walk = self
            ._repository
            .revwalk()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.set_sorting(if line_mode {
            Sort::TOPOLOGICAL
        } else {
            Sort::TIME
        })
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        walk.push(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut revisions = Vec::new();
        for oid in walk {
            let oid = oid.map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let Some(selected) = selections.remove(&oid) else {
                continue;
            };
            let selected = merge_file_history_selections(selected);
            let commit = self.commit_start(oid)?;
            let mut parents = Vec::new();
            if commit.parent_count() == 0 {
                parents.push(self.file_history_parent(&commit, None, &selected, search)?);
            } else {
                for parent in commit.parents() {
                    parents.push(self.file_history_parent(
                        &commit,
                        Some(&parent),
                        &selected,
                        search,
                    )?);
                }
            }
            // An unchanged parent is the ancestry of the selected content, not
            // an instruction to visit unrelated changes on every merge side.
            let unchanged = parents.iter().position(|parent| !parent.changed);
            let changed = unchanged.is_none();
            let patches = if line_mode && commit.parent_count() <= 1 && changed {
                parents[0].patches.concat()
            } else {
                String::new()
            };
            for (index, parent) in parents.into_iter().enumerate() {
                if unchanged.is_some_and(|selected| selected != index) {
                    continue;
                }
                if let Some(oid) = parent.oid {
                    selections.entry(oid).or_default().extend(parent.selections);
                }
            }
            if changed && (line_mode || commit.parent_count() <= 1) {
                revisions.push(GitFileHistoryRevision {
                    commit: commit_value(&commit)?,
                    diff: patches,
                });
                if revisions.len() == limit {
                    break;
                }
            }
        }
        Ok(revisions)
    }

    fn file_history_parent(
        &self,
        commit: &git2::Commit<'_>,
        parent: Option<&git2::Commit<'_>>,
        selected: &[FileHistorySelection],
        search: Option<&str>,
    ) -> Result<FileHistoryParent, GitRepositoryError> {
        let new_tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let old_tree = parent
            .map(git2::Commit::tree)
            .transpose()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = DiffOptions::new();
        options
            .context_lines(0)
            .force_text(true)
            .include_typechange(true);
        let mut diff = self
            ._repository
            .diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        diff.find_similar(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut result = FileHistoryParent {
            oid: parent.map(git2::Commit::id),
            selections: Vec::new(),
            changed: false,
            patches: Vec::new(),
        };
        for selection in selected {
            let delta = diff.deltas().enumerate().find(|(_, delta)| {
                delta.new_file().path().and_then(Path::to_str) == Some(&selection.path)
                    || (delta.status() == git2::Delta::Deleted
                        && delta.old_file().path().and_then(Path::to_str) == Some(&selection.path))
            });
            let old_path = match delta.as_ref() {
                Some((_, delta)) if delta.status() == git2::Delta::Added => None,
                Some((_, delta)) => diff_path(delta.old_file().path())?,
                None => Some(selection.path.clone()),
            };
            let old_oid = match (parent, old_path.as_ref()) {
                (Some(parent), Some(path)) => self.lookup_blob_at(parent.id(), path)?,
                _ => None,
            };
            let new_oid = self.lookup_blob_at(commit.id(), &selection.path)?;
            match &selection.ranges {
                None => {
                    let changed = if let Some(search) = search {
                        let old = old_oid.map(|oid| self.read_blob(oid)).transpose()?;
                        let new = new_oid.map(|oid| self.read_blob(oid)).transpose()?;
                        literal_occurrences(old.as_deref().unwrap_or(&[]), search.as_bytes())
                            != literal_occurrences(new.as_deref().unwrap_or(&[]), search.as_bytes())
                    } else {
                        delta.is_some()
                    };
                    result.changed |= changed;
                    result.selections.push(FileHistorySelection {
                        path: old_path.unwrap_or_else(|| selection.path.clone()),
                        ranges: None,
                    });
                }
                Some(ranges) => {
                    let hunks = match delta.as_ref() {
                        Some((index, _)) => match git2::Patch::from_diff(&diff, *index)
                            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                        {
                            Some(patch) => file_history_hunks(&patch)?,
                            None => {
                                return Err(file_history_error("native line patch unavailable"))
                            }
                        },
                        None => Vec::new(),
                    };
                    let mut old_ranges = Vec::new();
                    let mut rendered = String::new();
                    for range in ranges {
                        let old_range = map_file_history_range(range, &hunks)?;
                        let changed = hunks.iter().any(|hunk| {
                            if hunk.new.is_empty() {
                                range.start < hunk.new.start && hunk.new.start < range.end
                            } else {
                                range.start < hunk.new.end && hunk.new.start < range.end
                            }
                        });
                        result.changed |= changed;
                        if changed {
                            let (index, _) = delta.as_ref().ok_or_else(|| {
                                file_history_error("changed range has no native delta")
                            })?;
                            let mut patch = git2::Patch::from_diff(&diff, *index)
                                .map_err(|error| {
                                    GitRepositoryError::Reference(error_details(error))
                                })?
                                .ok_or_else(|| {
                                    file_history_error("native line patch unavailable")
                                })?;
                            let old = old_oid.map(|oid| self.read_blob(oid)).transpose()?;
                            let new = new_oid
                                .ok_or_else(|| file_history_error("selected file has no blob"))
                                .and_then(|oid| self.read_blob(oid))?;
                            let (header, body) = render_file_history_range(
                                &mut patch,
                                old.as_deref().unwrap_or(&[]),
                                &new,
                                &old_range,
                                range,
                            )?;
                            if rendered.is_empty() {
                                rendered.push_str(&header);
                            }
                            rendered.push_str(&body);
                        }
                        if old_oid.is_some() && !old_range.is_empty() {
                            old_ranges.push(old_range);
                        }
                    }
                    if !rendered.is_empty() {
                        result.patches.push(rendered);
                    }
                    if !old_ranges.is_empty() {
                        result.selections.push(FileHistorySelection {
                            path: old_path
                                .ok_or_else(|| file_history_error("missing ancestor path"))?,
                            ranges: Some(old_ranges),
                        });
                    }
                }
            }
        }
        Ok(result)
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

    pub fn reword_head_commit(&self, description: &str) -> Result<Oid, GitRepositoryError> {
        let head = self.head_commit()?;

        for entry in self.raw_worktree_status()? {
            if entry.conflicted
                || (!entry.ignored && (!entry.staged.is_empty() || !entry.worktree.is_empty()))
            {
                return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                    code: "DirtyWorktree".to_owned(),
                    message: "cannot reword HEAD: worktree is dirty".to_owned(),
                }));
            }
        }

        if description.as_bytes().contains(&0) {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitMessage".to_owned(),
                message: "commit message contains a NUL byte".to_owned(),
            }));
        }

        self.require_commit_allowed()?;

        let object = self
            ._repository
            .find_object(head, None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if object.kind() != Some(git2::ObjectType::Commit) {
            return Err(GitRepositoryError::InvalidInput(GitErrorDetails {
                code: "InvalidCommitObject".to_owned(),
                message: "HEAD object is not a commit".to_owned(),
            }));
        }
        let odb = self
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let raw = odb
            .read(head)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let separator = raw
            .data()
            .windows(2)
            .position(|window| window == b"\n\n")
            .ok_or_else(|| {
                GitRepositoryError::InvalidInput(GitErrorDetails {
                    code: "InvalidCommitObject".to_owned(),
                    message: "HEAD commit has no header/message separator".to_owned(),
                })
            })?;

        let mut rewritten = raw.data()[..separator + 2].to_vec();
        rewritten.extend_from_slice(description.as_bytes());
        let new_head = odb
            .write(git2::ObjectType::Commit, &rewritten)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;

        let head_reference = self
            ._repository
            .find_reference("HEAD")
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let resolved = head_reference
            .resolve()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let direct_name = reference_name(&resolved)?;
        self.update_reference_cas(&direct_name, new_head, Some(head))?;

        Ok(new_head)
    }

    pub fn optional_head_commit(&self) -> Result<Option<Oid>, GitRepositoryError> {
        match self.head_commit() {
            Ok(head) => Ok(Some(head)),
            Err(GitRepositoryError::Reference(details)) if details.code == "UnbornHead" => Ok(None),
            Err(error) => Err(error),
        }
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

    pub fn is_path_ignored(&self, path: &str) -> Result<bool, GitRepositoryError> {
        self._repository
            .is_path_ignored(Path::new(path))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))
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
        let mut entries = Vec::new();
        for delta in diff.deltas() {
            let old_path = diff_path(delta.old_file().path())?;
            let new_path = diff_path(delta.new_file().path())?;
            if delta.status() == git2::Delta::Modified
                && matches!(
                    delta.new_file().mode(),
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable
                )
            {
                if let Some(path) = new_path.as_deref() {
                    let bytes = self.read_worktree_bytes(path)?.ok_or_else(|| {
                        GitRepositoryError::Reference(GitErrorDetails {
                            code: "NotFound".to_owned(),
                            message: format!("worktree diff path disappeared: {path}"),
                        })
                    })?;
                    let clean = self.clean_worktree_form(path, &bytes)?;
                    let oid = Oid::hash_object(git2::ObjectType::Blob, &clean)
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    if oid == delta.old_file().id()
                        && delta.old_file().mode() == delta.new_file().mode()
                    {
                        continue;
                    }
                }
            }
            let (old_path, new_path) = match delta.status() {
                git2::Delta::Added | git2::Delta::Untracked => (None, new_path),
                git2::Delta::Deleted => (old_path, None),
                _ => (old_path, new_path),
            };
            entries.push(GitDiffEntry {
                status: delta.status(),
                old_path,
                new_path,
                old_oid: diff_oid(delta.old_file().id()),
                new_oid: diff_oid(delta.new_file().id()),
            });
        }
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

    fn filter_checkout_bytes(
        &self,
        path: &Path,
        bytes: &[u8],
        operation: gix_filter::driver::Operation,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let Some(driver) =
            self.checkout_filter_driver(path, AttrCheckFlags::default(), operation)?
        else {
            return Ok(bytes.to_vec());
        };
        driver
            .apply(
                self.info.worktree.as_deref().unwrap_or(&self.info.git_dir),
                path,
                bytes,
                operation,
            )
            .map_err(GitRepositoryError::CheckoutForm)
    }

    fn checkout_filter_driver(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
        operation: gix_filter::driver::Operation,
    ) -> Result<Option<crate::checkout_filter::Driver>, GitRepositoryError> {
        let filter = checkout_form_attribute(&self._repository, path, "filter", flags)?;
        let name = match filter {
            AttrValue::String(name) => name,
            AttrValue::Bytes(bytes) => {
                return Err(malformed_checkout_attribute_bytes("filter", bytes));
            }
            AttrValue::Unspecified | AttrValue::False | AttrValue::True => {
                return Ok(None);
            }
        };
        let process = self
            .config_value(&format!("filter.{name}.process"))?
            .filter(|command| !command.is_empty());
        let command = match &process {
            Some(command) => Some(command.clone()),
            None => self
                .config_value(&format!("filter.{name}.{}", operation.as_str()))?
                .filter(|command| !command.is_empty()),
        };
        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
        let required = match config.get_bool(&format!("filter.{name}.required")) {
            Ok(value) => value,
            Err(error) if error.code() == ErrorCode::NotFound => false,
            Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
        };
        Ok(Some(crate::checkout_filter::Driver {
            name: name.to_owned(),
            command,
            process: process.is_some(),
            required,
        }))
    }

    pub fn clean_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let path = path.as_ref();
        let policy = self.checkout_form_policy(path)?;
        let bytes =
            self.filter_checkout_bytes(path, bytes, gix_filter::driver::Operation::Clean)?;
        let bytes = if policy.has_encoding() {
            policy
                .clean(&bytes)
                .map_err(GitRepositoryError::CheckoutForm)?
        } else {
            bytes
        };
        let bytes = bytes.as_slice();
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
        self.worktree_form_from_bytes(path, &bytes)
    }

    pub(crate) fn worktree_form_from_bytes<P: AsRef<Path>>(
        &self,
        path: P,
        bytes: &[u8],
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let path = path.as_ref();
        let policy = self.checkout_form_policy(path)?;
        let bytes = self.checkout_builtin_form(path, bytes, policy, AttrCheckFlags::default())?;
        self.filter_checkout_bytes(path, &bytes, gix_filter::driver::Operation::Smudge)
    }

    pub(crate) fn checkout_form_reader_at(&self, commit: Oid) -> Result<Self, GitRepositoryError> {
        let reader = Self::open(&self.info.git_dir)?;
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
        self.checkout_builtin_form(path, blob.content(), policy, AttrCheckFlags::INDEX_ONLY)
    }

    fn checkout_builtin_form(
        &self,
        path: &Path,
        bytes: &[u8],
        policy: CheckoutFormPolicy,
        flags: AttrCheckFlags,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let (encoding, policy) = match policy {
            CheckoutFormPolicy::Encoded { encoding, eol } => (
                Some(encoding),
                match eol {
                    CheckoutFormEol::Preserve => CheckoutFormPolicy::Preserve,
                    CheckoutFormEol::Lf => CheckoutFormPolicy::Lf,
                    CheckoutFormEol::Crlf => CheckoutFormPolicy::Crlf,
                },
            ),
            policy => (None, policy),
        };
        let bytes = self.checkout_eol_form(path, bytes, policy, flags)?;
        // Reads fail before smudge on malformed encoding. SDK mutation's diagnostic
        // and continue behavior must not be used for reads or public DPK apply.
        convert_checkout_form(
            &bytes,
            &CheckoutFormPolicy::with_encoding(encoding, CheckoutFormPolicy::Preserve),
        )
        .map_err(GitRepositoryError::CheckoutForm)
    }

    fn checkout_eol_form(
        &self,
        path: &Path,
        bytes: &[u8],
        policy: CheckoutFormPolicy,
        flags: AttrCheckFlags,
    ) -> Result<Vec<u8>, GitRepositoryError> {
        let text = checkout_form_attribute(&self._repository, path, "text", flags)?;
        let automatic = match text {
            AttrValue::False => return Ok(bytes.to_vec()),
            AttrValue::True => false,
            AttrValue::Unspecified => {
                let eol = checkout_form_attribute(&self._repository, path, "eol", flags)?;
                if matches!(eol, AttrValue::Unspecified)
                    && !self
                        .local_config_value("core.autocrlf")?
                        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
                {
                    return Ok(bytes.to_vec());
                }
                matches!(eol, AttrValue::Unspecified)
            }
            AttrValue::String(text) => match text.to_ascii_lowercase().as_str() {
                "false" => return Ok(bytes.to_vec()),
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
                checkout_form_attribute(&self._repository, path, "eol", flags,)?,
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
        if policy != CheckoutFormPolicy::Crlf || (automatic && automatic_checkout_preserves(bytes))
        {
            return Ok(bytes.to_vec());
        }
        let mut bytes = bytes.to_vec();
        convert_checkout_eol(
            &mut bytes,
            gix_filter::eol::AttributesDigest::TextCrlf,
            gix_filter::eol::Configuration::default(),
        )?;
        Ok(bytes)
    }

    pub fn read_head_worktree_form<P: AsRef<Path>>(
        &self,
        path: P,
    ) -> Result<Option<Vec<u8>>, GitRepositoryError> {
        let path = path.as_ref();
        let Some(bytes) = self.read_blob_at_head(path)? else {
            return Ok(None);
        };
        self.worktree_form_from_bytes(path, &bytes).map(Some)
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
        let sparse = self.sparse_reset_selection(target)?;
        self.materialize_checkout_selected(target, Path::new(""), Some(target), sparse.as_ref())?;
        self._repository
            .reset(commit.as_object(), ResetType::Mixed, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        if let Some(selected) = sparse {
            let mut index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let entries: Vec<_> = index.iter().collect();
            for mut entry in entries {
                if !selected.contains(&materialization_path(&entry)?) {
                    entry.flags |= git2::IndexEntryFlag::EXTENDED.bits();
                    entry.flags_extended |= git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        Ok(())
    }

    fn sparse_reset_selection(
        &self,
        target: Oid,
    ) -> Result<Option<BTreeSet<PathBuf>>, GitRepositoryError> {
        let config = self
            ._repository
            .config()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let boolean = |key| match config.get_bool(key) {
            Ok(value) => Ok(value),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
            Err(error) => Err(GitRepositoryError::Reference(error_details(error))),
        };
        if !boolean("core.sparseCheckout")? {
            return Ok(None);
        }
        let path = self._repository.path().join("info").join("sparse-checkout");
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(sparse_checkout_file_error(
                    &path,
                    "read sparse-checkout file",
                    error,
                ));
            }
        };
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let mut patterns = Vec::new();
        for mut line in bytes.split(|byte| *byte == b'\n') {
            line = line.strip_suffix(b"\r").unwrap_or(line);
            while line.last() == Some(&b' ') {
                let escapes = line[..line.len() - 1]
                    .iter()
                    .rev()
                    .take_while(|byte| **byte == b'\\')
                    .count();
                if escapes % 2 != 0 {
                    break;
                }
                line = &line[..line.len() - 1];
            }
            if line.first() == Some(&b'#') {
                continue;
            }
            if let Some(pattern) = gix_glob::Pattern::from_bytes(line) {
                patterns.push(pattern);
            }
        }
        let case = if boolean("core.ignoreCase")? {
            gix_glob::pattern::Case::Fold
        } else {
            gix_glob::pattern::Case::Sensitive
        };
        let tree = self
            .commit_start(target)?
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = BTreeSet::new();
        for entry in index.iter() {
            if sparse_reset_path_selected(&entry.path, entry.mode, &patterns, case) {
                selected.insert(materialization_path(&entry)?);
            }
        }
        Ok(Some(selected))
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

        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
        self._repository
            .reset(target_commit.as_object(), ResetType::Mixed, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub fn checkout_detached(&self, target: Oid) -> Result<(), GitRepositoryError> {
        self.commit_start(target)?;
        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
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

        self.materialize_checkout(target, path, None)
    }

    fn checkout_conversion(
        &self,
        path: &Path,
        flags: AttrCheckFlags,
    ) -> Result<CheckoutConversion, GitRepositoryError> {
        use gix_filter::eol::{AttributesDigest, AutoCrlf, Configuration, Mode};
        self.checkout_form_policy_with_flags(path, flags)?;
        let attribute = |name| checkout_form_attribute(&self._repository, path, name, flags);
        let encoding = self.checkout_encoding_with_flags(path, flags)?;
        let text = attribute("text")?;
        let eol = attribute("eol")?;
        let automatic =
            matches!(text, AttrValue::String(value) if value.eq_ignore_ascii_case("auto"));
        let binary = matches!(text, AttrValue::False)
            || matches!(text, AttrValue::String(value) if value.eq_ignore_ascii_case("false"));
        let autocrlf = self
            .config_value("core.autocrlf")?
            .map(|value| value.to_ascii_lowercase());
        let auto_crlf = match autocrlf.as_deref() {
            Some("true") => AutoCrlf::Enabled,
            Some("input") => AutoCrlf::Input,
            None | Some("false") => AutoCrlf::Disabled,
            Some(value) => return Err(malformed_checkout_config("core.autocrlf", value)),
        };
        let configured_eol = self
            .config_value("core.eol")?
            .map(|value| value.to_ascii_lowercase());
        let config_eol = match configured_eol.as_deref() {
            Some("lf") => Some(Mode::Lf),
            Some("crlf") => Some(Mode::CrLf),
            None | Some("native") => None,
            Some(value) => return Err(malformed_checkout_config("core.eol", value)),
        };
        let eol_config = Configuration {
            auto_crlf,
            eol: config_eol,
        };
        let eol = if binary || matches!(eol, AttrValue::False) {
            AttributesDigest::Binary
        } else {
            match eol {
                AttrValue::String(value) if value.eq_ignore_ascii_case("crlf") => {
                    if automatic {
                        AttributesDigest::TextAutoCrlf
                    } else {
                        AttributesDigest::TextCrlf
                    }
                }
                AttrValue::String(value) if value.eq_ignore_ascii_case("lf") => {
                    if automatic {
                        AttributesDigest::TextAutoInput
                    } else {
                        AttributesDigest::TextInput
                    }
                }
                _ if automatic => AttributesDigest::TextAuto,
                _ if matches!(text, AttrValue::True | AttrValue::String(_)) => {
                    AttributesDigest::Text
                }
                _ => auto_crlf.into(),
            }
        };
        let driver =
            self.checkout_filter_driver(path, flags, gix_filter::driver::Operation::Smudge)?;
        Ok(CheckoutConversion {
            ident: matches!(attribute("ident")?, AttrValue::True),
            eol,
            eol_config,
            encoding,
            driver,
        })
    }

    fn checkout_clean_admission(&self) -> Result<(), GitRepositoryError> {
        let admission = Self::discover(&self.info.git_dir)?;
        let odb = admission
            ._repository
            .odb()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        // Clean admission must not persist a dirty buffer through blob_writer.
        let _memory = odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let diff = admission
            ._repository
            .diff_index_to_workdir(None, None)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        for delta in diff.deltas() {
            if delta.status() != git2::Delta::Modified
                || !matches!(
                    delta.new_file().mode(),
                    git2::FileMode::Blob | git2::FileMode::BlobExecutable
                )
            {
                continue;
            }
            let path = delta
                .new_file()
                .path()
                .map(Path::to_path_buf)
                .ok_or_else(|| index_input_error("checkout admission path is missing"))?;
            let bytes = admission
                .read_worktree_bytes(&path)?
                .ok_or_else(|| index_input_error("checkout admission path disappeared"))?;
            admission.clean_worktree_form(&path, &bytes)?;
        }
        Ok(())
    }

    pub(crate) fn ensure_clean_worktree_for_checkout(&self) -> Result<(), GitRepositoryError> {
        let dirty = self
            .worktree_status()?
            .into_iter()
            .filter(|entry| {
                !entry.ignored
                    && entry.path != ".sd"
                    && !entry.path.starts_with(".sd/")
                    && !entry.path.starts_with(".sd\\")
            })
            .filter(|entry| {
                entry.conflicted || !entry.staged.is_empty() || !entry.worktree.is_empty()
            })
            .map(|entry| entry.path)
            .collect::<Vec<_>>();
        if dirty.is_empty() {
            Ok(())
        } else {
            Err(GitRepositoryError::Head(GitErrorDetails {
                code: "DirtyWorktree".to_owned(),
                message: format!(
                    "opened or modified files block checkout: {}",
                    dirty.join(", ")
                ),
            }))
        }
    }

    fn materialize_checkout(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
    ) -> Result<(), GitRepositoryError> {
        self.materialize_checkout_selected(target, scope, attribute_commit, None)
    }

    fn materialize_checkout_selected(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
        sparse: Option<&BTreeSet<PathBuf>>,
    ) -> Result<(), GitRepositoryError> {
        self.with_index_transaction(|| {
            self.materialize_checkout_locked(target, scope, attribute_commit, sparse)
        })
    }

    fn materialize_checkout_locked(
        &self,
        target: Oid,
        scope: &Path,
        attribute_commit: Option<Oid>,
        sparse: Option<&BTreeSet<PathBuf>>,
    ) -> Result<(), GitRepositoryError> {
        let root = self
            .info
            .worktree
            .as_deref()
            .ok_or_else(|| index_input_error("checkout requires a working tree"))?;
        let native = open_native_repository(&self.info.git_dir)
            .map_err(|error| GitRepositoryError::Discover(error_details(error)))?;
        let original = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let tree = native
            .find_commit(target)
            .and_then(|commit| commit.tree())
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut target_index = materialization_scratch(&original, None)?;
        target_index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        for mut entry in target_index
            .iter()
            .filter(|entry| entry.flags & git2::IndexEntryFlag::VALID.bits() != 0)
            .collect::<Vec<_>>()
        {
            entry.flags &= !git2::IndexEntryFlag::VALID.bits();
            target_index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let attributes = match attribute_commit {
            Some(commit) => self.checkout_form_reader_at(commit)?,
            None => Self::discover(&self.info.git_dir)?,
        };
        let attribute_flags = if attribute_commit.is_some() {
            AttrCheckFlags::INDEX_ONLY
        } else {
            AttrCheckFlags::default()
        };
        // Resolve all source policies before a selected .gitattributes can change.
        let mut leaves = Vec::new();
        let mut blockers = BTreeSet::new();
        let mut sparse_index = if let Some(selected) = sparse {
            let mut index = git2::Index::new()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in target_index.iter() {
                if selected.contains(&materialization_path(&entry)?) {
                    index
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                }
            }
            Some(index)
        } else {
            None
        };
        let selection = materialization_batch_selection(
            &native,
            sparse_index.as_mut().unwrap_or(&mut target_index),
            scope,
        );
        let target_entries: Vec<_> = target_index.iter().collect();
        for entry in target_entries {
            let path = materialization_path(&entry)?;
            if !path.starts_with(scope) || sparse.is_some_and(|selected| !selected.contains(&path))
            {
                continue;
            }
            let selected = match &selection {
                Ok(selected) => selected.contains(&path),
                // Replay selection and policy in the original order. A later
                // native tree error must not hide an earlier selected policy.
                Err(_) => {
                    let mut selected = git2::Index::new()
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    selected
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    materialization_selection(&native, &mut selected, &path)?
                        == CheckoutSelection::Selected
                }
            };
            if !selected {
                continue;
            }
            if let Some(blocker) = materialization_blocker(root, &path, entry.mode)? {
                blockers.insert(blocker);
            }
            let conversion = if matches!(entry.mode, 0o100644 | 0o100755) {
                Some(attributes.checkout_conversion(&path, attribute_flags)?)
            } else {
                None
            };
            leaves.push(CheckoutLeaf {
                entry,
                path,
                conversion,
            });
        }
        selection?;
        let mut deletions = BTreeSet::new();
        let mut baseline =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        match native.head().and_then(|head| head.peel_to_tree()) {
            Ok(head_tree) => baseline
                .read_tree(&head_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?,
            Err(error) if error.code() == ErrorCode::UnbornBranch => {}
            Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
        }
        for entry in original.iter().chain(baseline.iter()) {
            let path = materialization_path(&entry)?;
            if path.starts_with(scope) && target_index.get_path(&path, 0).is_none() {
                if entry.mode == 0o160000 && leaves.iter().any(|leaf| leaf.path.starts_with(&path))
                {
                    blockers.insert(path.clone());
                }
                deletions.insert(path);
            }
        }
        if leaves.is_empty() && deletions.is_empty() && sparse.is_none() {
            return Ok(());
        }
        let (preparation, writer, metadata) = {
            let open = || {
                open_native_repository(&self.info.git_dir)
                    .map_err(|error| GitRepositoryError::Discover(error_details(error)))
            };
            (open()?, open()?, open()?)
        };
        let preparation_odb = preparation
            .odb()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let _preparation_memory = preparation_odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        // Literal native scope excludes every path outside the removal target.
        let empty_tree = preparation
            .find_tree(
                preparation
                    .treebuilder(None)
                    .and_then(|builder| builder.write())
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?,
            )
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut writer_original = materialization_scratch(&original, None)?;
        writer
            .set_index(&mut writer_original)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let writer_odb = writer
            .odb()
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let writer_memory = writer_odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let metadata_odb = metadata
            .odb()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let metadata_memory = metadata_odb
            .add_new_mempack_backend(3)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut metadata_index = metadata
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        metadata_index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        leaves.sort_by_key(|leaf| match leaf.entry.mode {
            0o120000 => 1,
            0o160000 => 2,
            _ => 0,
        });
        struct PreparedCheckoutLeaf {
            entry: git2::IndexEntry,
            path: PathBuf,
            converted: Option<Vec<u8>>,
            nonregular: bool,
        }
        // Pre-stage every blob read and smudge/encoding conversion before mutating
        // or deleting any live worktree path so filter failures leave the worktree intact.
        let mut prepared_leaves = Vec::with_capacity(leaves.len());
        for leaf in leaves {
            let nonregular = leaf.conversion.is_none();
            let converted = if let Some(conversion) = leaf.conversion {
                let blob = native
                    .find_blob(leaf.entry.id)
                    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                Some(conversion.apply(root, &leaf.path, leaf.entry.id, blob.content())?)
            } else {
                None
            };
            prepared_leaves.push(PreparedCheckoutLeaf {
                entry: leaf.entry,
                path: leaf.path,
                converted,
                nonregular,
            });
        }
        if let Some(selected) = sparse {
            for entry in original.iter() {
                let path = materialization_path(&entry)?;
                if !selected.contains(&path) && target_index.get_path(&path, 0).is_some() {
                    preparation
                        .checkout_tree(
                            empty_tree.as_object(),
                            Some(&mut materialization_options(&path)),
                        )
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                }
            }
        }
        for path in &deletions {
            if prepared_leaves
                .iter()
                .any(|leaf| leaf.path.starts_with(path))
            {
                continue;
            }
            native
                .checkout_index(
                    Some(sparse_index.as_mut().unwrap_or(&mut target_index)),
                    Some(&mut materialization_options(path)),
                )
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        for path in &blockers {
            materialization_remove(&preparation, &empty_tree, root, path)?;
        }
        let publication_source = if scope.as_os_str().is_empty() {
            &target_index
        } else {
            &original
        };
        let mut publication = materialization_scratch(publication_source, None)?;
        for path in &deletions {
            if publication.get_path(path, 0).is_some() {
                publication
                    .remove_path(path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        for leaf in prepared_leaves {
            let mut entry = leaf.entry;
            let canonical = entry.id;
            let nonregular = leaf.nonregular;
            if !nonregular {
                materialization_remove(&preparation, &empty_tree, root, &leaf.path)?;
            }
            {
                if let Some(bytes) = leaf.converted {
                    entry.id = writer_odb
                        .write(git2::ObjectType::Blob, &bytes)
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                }
                if nonregular {
                    let writer_tree = writer
                        .find_tree(tree.id())
                        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
                    writer
                        .checkout_tree(
                            writer_tree.as_object(),
                            Some(&mut materialization_options(&leaf.path)),
                        )
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                } else {
                    let mut scratch = git2::Index::new()
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    scratch
                        .add(&entry)
                        .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                    writer
                        .checkout_index(
                            Some(&mut scratch),
                            Some(&mut materialization_options(&leaf.path)),
                        )
                        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
                }
            }
            if entry.mode != 0o160000 {
                // Keep native index capabilities (notably core.filemode), on a
                // target-backed handle distinct from the original-index writer.
                metadata_index
                    .add_path(&leaf.path)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
                entry = metadata_index
                    .get_path(&leaf.path, 0)
                    .ok_or_else(|| index_input_error("native checkout metadata is missing"))?;
                entry.id = canonical;
                metadata_index
                    .add(&entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            // Temporary writer indexes have left scope. Every retained index now
            // contains canonical IDs before either private backend is cleared.
            writer_memory
                .reset()
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
            metadata_memory
                .reset()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            publication
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        {
            let mut index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .clear()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            for entry in publication.iter() {
                index
                    .add(&entry)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))
        }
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
        self.commit_start(target)?;
        self.checkout_clean_admission()?;
        self.materialize_checkout(target, Path::new(""), Some(target))?;
        self._repository
            .set_head(&reference_name)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        Ok(())
    }

    pub(crate) fn with_index_transaction<T, E>(
        &self,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<GitRepositoryError> + fmt::Display,
    {
        let mut original = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let index_path = self._repository.path().join("index");
        // Nested checkouts use the reserved private index, not another index.lock.
        if original.path() != Some(index_path.as_path()) {
            return operation();
        }
        #[cfg(test)]
        run_test_before_index_lock_hook();
        let result = write_index_transaction(self._repository.path(), |temporary_index, _| {
            let mut private = git2::Index::open(temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            self._repository
                .set_index(&mut private)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            let edited = operation();
            let restored = self
                ._repository
                .set_index(&mut original)
                .map_err(|error| GitRepositoryError::Index(error_details(error)));
            match (edited, restored) {
                (Err(error), Err(restore)) => Err(index_input_error(&format!(
                    "{error}; restoring the repository index handle failed: {restore}"
                ))
                .into()),
                (Err(error), Ok(())) => Err(error),
                (Ok(_), Err(error)) => Err(error.into()),
                (Ok(value), Ok(())) => Ok(value),
            }
        });
        if result.is_ok() {
            original
                .read(true)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        result
    }

    pub(crate) fn checkout_reference_cas(
        &self,
        reference_name: &str,
        expected: Oid,
        target: Oid,
        attached: bool,
    ) -> Result<(), GitRepositoryError> {
        self.checkout_reference_at(reference_name, Some(expected), expected, target, attached)
    }

    pub(crate) fn checkout_reference_at(
        &self,
        reference_name: &str,
        expected: Option<Oid>,
        expected_head: Oid,
        target: Oid,
        attached: bool,
    ) -> Result<(), GitRepositoryError> {
        // Lock references before index.lock (RepoRef < GitIndex) so refs never
        // advance before index publication succeeds.
        let mut transaction = self
            ._repository
            .transaction()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        transaction
            .lock_ref("HEAD")
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        transaction
            .lock_ref(reference_name)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let actual = match self._repository.find_reference(reference_name) {
            Ok(reference) => Some(reference.target().ok_or_else(|| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "InvalidReferenceTarget".to_owned(),
                    message: format!("{reference_name} must point directly to a commit"),
                })
            })?),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if actual != expected || self.head_commit()? != expected_head {
            return Err(GitRepositoryError::Head(GitErrorDetails {
                code: "HeadTipMismatch".to_owned(),
                message: format!("HEAD or {reference_name} changed before checkout"),
            }));
        }

        let mut materialized_worktree = false;
        let index_publish = self.with_index_transaction(|| {
            self.checkout_clean_admission()?;
            self.ensure_clean_worktree_for_checkout()?;
            self.materialize_checkout(target, Path::new(""), Some(target))?;
            materialized_worktree = true;
            Ok::<(), GitRepositoryError>(())
        });
        if let Err(error) = index_publish {
            drop(transaction);
            if materialized_worktree {
                // Refs and .git/index stayed at expected_head while the worktree moved to target.
                if let Err(rollback) =
                    self.materialize_checkout(expected_head, Path::new(""), Some(expected_head))
                {
                    return Err(GitRepositoryError::Head(GitErrorDetails {
                        code: "CheckoutRollbackFailed".to_owned(),
                        message: format!(
                            "{error}; worktree rollback to {expected_head} failed: {rollback}"
                        ),
                    }));
                }
            }
            return Err(error);
        }

        transaction
            .set_target(reference_name, target, None, "checkout")
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if attached {
            transaction.set_symbolic_target("HEAD", reference_name, None, "checkout")
        } else {
            transaction.set_target("HEAD", target, None, "checkout")
        }
        .map_err(|error| GitRepositoryError::Head(error_details(error)))?;

        #[cfg(test)]
        let ref_commit = if take_test_fail_ref_commit() {
            drop(transaction);
            Err(GitRepositoryError::Reference(GitErrorDetails {
                code: "InjectedRefCommitFailure".to_owned(),
                message: "injected ref commit failure".to_owned(),
            }))
        } else {
            transaction
                .commit()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))
        };
        #[cfg(not(test))]
        let ref_commit = transaction
            .commit()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)));

        if let Err(error) = ref_commit {
            if let Err(rollback) =
                self.materialize_checkout(expected_head, Path::new(""), Some(expected_head))
            {
                return Err(GitRepositoryError::Head(GitErrorDetails {
                    code: "CheckoutRollbackFailed".to_owned(),
                    message: format!(
                        "{error}; checkout rollback to {expected_head} failed: {rollback}"
                    ),
                }));
            }
            return Err(error);
        }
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
            write_index_backup(&backup_path, bytes)?;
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
        let persisted = open_native_repository(self._repository.path())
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
        let repository = open_native_repository(self._repository.path())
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

        if let Some(name) = ref_name
            .filter(|name| name.starts_with("refs/heads/") && name.len() > "refs/heads/".len())
        {
            git2::Reference::normalize_name(name, git2::ReferenceFormat::NORMAL)
                .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        }
        self.materialize_checkout(oid, Path::new(""), Some(oid))?;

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
            .reset(commit.as_object(), ResetType::Mixed, None)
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
        self.worktree_status_with_normalization(true)
    }

    pub(crate) fn raw_worktree_status(&self) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
        self.worktree_status_with_normalization(false)
    }

    pub(crate) fn missing_index_stat_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .iter()
            .filter(|entry| {
                matches!(entry.mode, 0o100644 | 0o100755)
                    && entry.flags & 0x3000 == 0
                    && entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits()
                        == 0
                    && entry.ctime == git2::IndexTime::new(0, 0)
                    && entry.mtime == git2::IndexTime::new(0, 0)
                    && entry.file_size == 0
            })
            .map(|entry| String::from_utf8(entry.path).map_err(|_| GitRepositoryError::NonUtf8Path))
            .collect()
    }

    pub(crate) fn refresh_index_stat_cache(&self) -> Result<(usize, usize), GitRepositoryError> {
        self.refresh_index_stat_cache_inner(false)
    }

    fn refresh_index_stat_cache_inner(
        &self,
        preserve_staged: bool,
    ) -> Result<(usize, usize), GitRepositoryError> {
        if self.missing_index_stat_paths()?.is_empty() {
            return Ok((0, 0));
        }
        self.with_index_transaction(|| {
            if !preserve_staged && !self.staged_index_paths()?.is_empty() {
                return Err(index_input_error(
                    "inspect staged content before refreshing index stat data",
                ));
            }
            let paths = self.missing_index_stat_paths()?;
            if paths.is_empty() {
                return Ok((0, 0));
            }
            let before = self.list_index_entries()?;
            let mut options = StatusOptions::new();
            options
                .show(git2::StatusShow::Workdir)
                .include_untracked(false)
                .update_index(true);
            let statuses = self
                ._repository
                .statuses(Some(&mut options))
                .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
            let dirty = statuses
                .iter()
                .map(|entry| {
                    std::str::from_utf8(entry.path_bytes())
                        .map(str::to_owned)
                        .map_err(|_| GitRepositoryError::NonUtf8Path)
                })
                .collect::<Result<BTreeSet<_>, _>>()?;
            if self.list_index_entries()? != before {
                return Err(index_input_error(
                    "index content changed during stat refresh",
                ));
            }
            let remaining = self.missing_index_stat_paths()?;
            if remaining.iter().any(|path| !dirty.contains(path)) {
                return Err(index_input_error(
                    "clean index stat data could not be refreshed",
                ));
            }
            Ok((paths.len() - remaining.len(), remaining.len()))
        })
    }

    fn worktree_status_with_normalization(
        &self,
        normalize: bool,
    ) -> Result<Vec<WorktreeEntry>, GitRepositoryError> {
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
            let raw_status = status_entry.status();
            let path = std::str::from_utf8(status_entry.path_bytes())
                .map_err(|_| GitRepositoryError::NonUtf8Path)?
                .to_owned();
            let status = if normalize {
                self.normalize_worktree_status(Path::new(&path), raw_status)?
            } else {
                raw_status
            };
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

    pub(crate) fn normalize_worktree_status(
        &self,
        path: &Path,
        mut status: LibgitStatus,
    ) -> Result<LibgitStatus, GitRepositoryError> {
        if status.contains(LibgitStatus::WT_DELETED) && !status.contains(LibgitStatus::CONFLICTED) {
            let index = self
                ._repository
                .index()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            if index.get_path(path, 0).is_some_and(|entry| {
                entry.flags_extended & git2::IndexEntryExtendedFlag::SKIP_WORKTREE.bits() != 0
            }) {
                // libgit2 reports sparse omissions as deletes. Keep staged changes intact.
                status.remove(LibgitStatus::WT_DELETED);
            }
        }
        if !status.contains(LibgitStatus::WT_MODIFIED)
            || status.intersects(
                LibgitStatus::CONFLICTED
                    | LibgitStatus::WT_NEW
                    | LibgitStatus::WT_DELETED
                    | LibgitStatus::WT_RENAMED
                    | LibgitStatus::WT_TYPECHANGE,
            )
        {
            return Ok(status);
        }

        let encoding = self.checkout_encoding_with_flags(path, AttrCheckFlags::default())?;
        let filter =
            checkout_form_attribute(&self._repository, path, "filter", AttrCheckFlags::default())?;
        let text =
            checkout_form_attribute(&self._repository, path, "text", AttrCheckFlags::default())?;
        let eol =
            checkout_form_attribute(&self._repository, path, "eol", AttrCheckFlags::default())?;
        if encoding.is_none()
            && !matches!(filter, AttrValue::String(_) | AttrValue::Bytes(_))
            && matches!(text, AttrValue::Unspecified | AttrValue::False)
            && matches!(eol, AttrValue::Unspecified | AttrValue::False)
        {
            return Ok(status);
        }

        let index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let Some(entry) = index.get_path(path, 0) else {
            return Ok(status);
        };
        let index_executable = match entry.mode {
            0o100644 => false,
            0o100755 => true,
            _ => return Ok(status),
        };

        let worktree = self.info.worktree.as_deref().ok_or_else(|| {
            GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            })
        })?;
        let worktree_path = worktree.join(path);
        let metadata = match std::fs::symlink_metadata(&worktree_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(status),
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        if !metadata.file_type().is_file() {
            return Ok(status);
        }

        let filemode_enabled = match self.local_config_value("core.filemode")? {
            None => !cfg!(windows),
            Some(value) => match value.trim().to_ascii_lowercase().as_str() {
                "" | "true" | "yes" | "on" | "1" => true,
                "false" | "no" | "off" | "0" => false,
                _ => return Err(malformed_checkout_config("core.filemode", &value)),
            },
        };
        if filemode_enabled {
            #[cfg(unix)]
            let worktree_executable = {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let worktree_executable = false;
            if worktree_executable != index_executable {
                return Ok(status);
            }
        }

        let bytes = match std::fs::read(&worktree_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(status),
            Err(error) => return Err(worktree_file_error(&worktree_path, error)),
        };
        let clean = self.clean_worktree_form(path, &bytes)?;
        let blob = self
            ._repository
            .find_blob(entry.id)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if clean == blob.content() {
            Ok(status & !LibgitStatus::WT_MODIFIED)
        } else {
            Ok(status)
        }
    }

    pub(crate) fn staged_index_paths(&self) -> Result<Vec<String>, GitRepositoryError> {
        let mut options = StatusOptions::new();
        options
            .show(git2::StatusShow::Index)
            .include_untracked(false)
            .update_index(false);
        let statuses = self
            ._repository
            .statuses(Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        statuses
            .iter()
            .map(|entry| {
                std::str::from_utf8(entry.path_bytes())
                    .map(str::to_owned)
                    .map_err(|_| GitRepositoryError::NonUtf8Path)
            })
            .collect()
    }

    pub(crate) fn worktree_diff_paths_scoped(
        &self,
        commit: Oid,
        paths: &[&str],
    ) -> Result<BTreeSet<String>, GitRepositoryError> {
        if self.info.worktree.is_none() {
            return Err(GitRepositoryError::Status(GitErrorDetails {
                code: "MissingWorktree".to_owned(),
                message: "repository has no configured worktree".to_owned(),
            }));
        }
        let commit = self
            ._repository
            .find_commit(commit)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut options = git2::DiffOptions::new();
        options
            .include_untracked(true)
            .recurse_untracked_dirs(true)
            .disable_pathspec_match(true);
        for path in paths {
            options.pathspec(path);
        }
        let diff = self
            ._repository
            .diff_tree_to_workdir(Some(&tree), Some(&mut options))
            .map_err(|error| GitRepositoryError::Status(error_details(error)))?;
        diff.deltas()
            .map(|delta| {
                delta
                    .new_file()
                    .path()
                    .or_else(|| delta.old_file().path())
                    .ok_or(GitRepositoryError::NonUtf8Path)
                    .and_then(|path| {
                        path.to_str()
                            .map(str::to_owned)
                            .ok_or(GitRepositoryError::NonUtf8Path)
                    })
            })
            .collect()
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
        let main_repository = open_native_repository(&main_path)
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
            let worktree = match self._repository.find_worktree(name) {
                Ok(worktree) => worktree,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            let path = worktree.path().to_path_buf();
            let repository = match open_native_repository(&path) {
                Ok(repository) => repository,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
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

        let mut options = git2::WorktreeAddOptions::new();
        // Skip libgit2's internal HEAD checkout because it opens a fresh handle without our
        // in-memory Windows long-path fallback; target checkout runs on linked_repository below.
        options.no_checkout();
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
        let linked_repository = open_native_repository(path)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let commit = linked_repository
            .find_commit(target)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let tree = commit
            .tree()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        // Populate and persist the target index before checkout so libgit2's attribute
        // session reads target `.gitattributes` entries while filtering files, and let
        // `checkout_tree` update the index stat cache for the checked-out worktree.
        let mut index = linked_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .read_tree(&tree)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        index
            .write()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        linked_repository
            .checkout_tree(commit.as_object(), Some(&mut checkout))
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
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

    pub fn worktree_add_detached_cow<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
        sparse_paths: Option<&[&str]>,
    ) -> Result<crate::worktree_cow::WorktreeCowReport, GitRepositoryError> {
        self.worktree_add_detached_cow_with_repository(path, target, sparse_paths)
            .map(|(report, _)| report)
    }

    pub(crate) fn worktree_add_detached_cow_with_repository<P: AsRef<Path>>(
        &self,
        path: P,
        target: Oid,
        sparse_paths: Option<&[&str]>,
    ) -> Result<(crate::worktree_cow::WorktreeCowReport, Self), GitRepositoryError> {
        let path = path.as_ref();
        let name = validate_worktree_path(path)?;
        let validated_sparse = match sparse_paths {
            Some(paths) => Some(validate_sparse_checkout_paths(paths)?),
            None => None,
        };
        self.commit_start(target)?;

        match std::fs::symlink_metadata(path) {
            Ok(_) => return Err(existing_worktree_path_error(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(worktree_path_io_error(path, error));
            }
        }

        let mut options = git2::WorktreeAddOptions::new();
        options.checkout_none(true);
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

        let materialize_result =
            (|| -> Result<(crate::worktree_cow::WorktreeCowReport, Self), GitRepositoryError> {
                let mut linked_git = GitRepository::discover(path)?;
                let report = crate::worktree_cow::materialize_worktree_with_backend(
                    &self._repository,
                    linked_git.native_repository(),
                    path,
                    target,
                    validated_sparse.as_deref(),
                    |oid, rel_path| {
                        linked_git
                            .read_blob_index_worktree_form(oid, rel_path)
                            .map_err(|error| error.to_string())
                    },
                    &crate::worktree_cow::NativeCowBackend,
                )
                .map_err(|error| match error {
                    crate::worktree_cow::WorktreeCowError::Git(git_error) => {
                        GitRepositoryError::Head(error_details(git_error))
                    }
                    crate::worktree_cow::WorktreeCowError::Io(message) => {
                        GitRepositoryError::Index(GitErrorDetails {
                            code: "WorktreeCowIo".to_owned(),
                            message,
                        })
                    }
                })?;
                // Refresh cached head/detached metadata after materialization detaches HEAD.
                linked_git.refresh_head_info()?;
                Ok((report, linked_git))
            })();

        drop(worktree);
        if materialize_result.is_err() {
            let _ = self.worktree_remove_force(path);
        }
        materialize_result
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

        let mut options = git2::WorktreeAddOptions::new();
        options.no_checkout();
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
        let linked_repository = open_native_repository(path)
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

    pub fn prunable_worktrees(&self) -> Result<Vec<PrunableGitWorktree>, GitRepositoryError> {
        let worktrees = self
            ._repository
            .worktrees()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut entries = Vec::new();

        for name in &worktrees {
            let name = name
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
                .ok_or_else(|| {
                    GitRepositoryError::Reference(GitErrorDetails {
                        code: "InvalidWorktreeName".to_owned(),
                        message: "worktree name is missing".to_owned(),
                    })
                })?;
            let worktree = match self._repository.find_worktree(name) {
                Ok(worktree) => worktree,
                Err(error) if error.code() == ErrorCode::NotFound => continue,
                Err(error) => {
                    return Err(GitRepositoryError::Reference(error_details(error)));
                }
            };
            if worktree
                .is_prunable(None)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
            {
                entries.push(PrunableGitWorktree {
                    name: name.to_owned(),
                    admin_dir: self._repository.commondir().join("worktrees").join(name),
                    worktree_path: worktree.path().to_path_buf(),
                });
            }
        }

        entries.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(entries)
    }

    pub fn prune_worktree_by_name(&self, name: &str) -> Result<bool, GitRepositoryError> {
        let worktree = match self._repository.find_worktree(name) {
            Ok(worktree) => worktree,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => {
                return Err(GitRepositoryError::Reference(error_details(error)));
            }
        };
        if !worktree
            .is_prunable(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?
        {
            return Ok(false);
        }
        worktree
            .prune(None)
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        Ok(true)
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
        let input_canonical = match path.canonicalize() {
            Ok(path) => Some(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(GitRepositoryError::Reference(GitErrorDetails {
                    code: format!("Io({:?})", error.kind()),
                    message: format!(
                        "could not resolve worktree path {}: {error}",
                        path.display()
                    ),
                }))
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
            if !proven_worktree_path_matches(path, worktree.path(), input_canonical.as_deref())? {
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

    pub(crate) fn check_ignored_checkout_collisions(
        &self,
        target: Oid,
    ) -> Result<(), GitRepositoryError> {
        let current = self
            ._repository
            .head()
            .and_then(|head| head.peel_to_tree())
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?;
        let root = self
            ._repository
            .workdir()
            .ok_or_else(|| index_input_error("force pull requires a working tree"))?;
        for entry in self.list_tree(target)? {
            if entry.kind == Some(git2::ObjectType::Tree) {
                continue;
            }
            let path = Path::new(&entry.path);
            let absolute = root.join(path);
            let metadata = match std::fs::symlink_metadata(&absolute) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(index_file_error(&absolute, error)),
            };
            match current.get_path(path) {
                Ok(entry) if entry.kind() != Some(git2::ObjectType::Tree) && !metadata.is_dir() => {
                    continue;
                }
                Ok(_) => {}
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
            }
            let mut candidates = vec![entry.path.clone()];
            if metadata.is_dir() {
                candidates.extend(
                    self.untracked_paths(true)?
                        .into_iter()
                        .filter(|candidate| Path::new(candidate).starts_with(path)),
                );
            }
            for candidate in candidates {
                if self
                    ._repository
                    .status_should_ignore(Path::new(&candidate))
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?
                {
                    return Err(index_input_error(&format!(
                        "ignored file blocks force pull: {candidate}"
                    )));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn save_recovery_stash(
        &self,
        message: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        // Native stash can clean files before it reports a locked index.
        self.with_index_transaction(|| Ok::<_, GitRepositoryError>(()))?;
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let signature = repository
            .signature()
            .or_else(|_| Signature::now("Soda recovery", "recovery@soda.invalid"))
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        match repository.stash_save(
            &signature,
            message,
            Some(git2::StashFlags::INCLUDE_UNTRACKED),
        ) {
            Ok(stash) => Ok(Some(stash)),
            Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(GitRepositoryError::Index(error_details(error))),
        }
    }

    pub(crate) fn find_recovery_stash(
        &self,
        message: &str,
    ) -> Result<Option<Oid>, GitRepositoryError> {
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = None;
        repository
            .stash_foreach(|_, saved_message, oid| {
                if saved_message.ends_with(message) {
                    selected = Some(*oid);
                    false
                } else {
                    true
                }
            })
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        Ok(selected)
    }

    pub(crate) fn apply_recovery_stash(&self, stash: Oid) -> Result<(), GitRepositoryError> {
        let saved = self.commit_start(stash)?;
        if saved
            .parent_id(0)
            .map_err(|error| GitRepositoryError::Head(error_details(error)))?
            != self.head_commit()?
        {
            return Err(index_input_error(
                "recovery stash does not belong to the current HEAD",
            ));
        }
        let mut transaction = self
            ._repository
            .transaction()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        transaction
            .lock_ref("refs/stash")
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let mut repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut selected = None;
        repository
            .stash_foreach(|index, _, oid| {
                if *oid == stash {
                    selected = Some(index);
                    false
                } else {
                    true
                }
            })
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let selected = selected.ok_or_else(|| {
            index_input_error(&format!(
                "recovery stash {stash} is no longer listed; recover it with git stash apply --index {stash}"
            ))
        })?;
        let mut options = git2::StashApplyOptions::new();
        options.reinstantiate_index();
        repository
            .stash_apply(selected, Some(&mut options))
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
        let parent = self.optional_head_commit()?;
        let mut index =
            git2::Index::new().map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        if let Some(parent) = parent {
            let parent_commit = self
                ._repository
                .find_commit(parent)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let parent_tree = parent_commit
                .tree()
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            index
                .read_tree(&parent_tree)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }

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
        let parent_oids = parent.into_iter().collect::<Vec<_>>();
        self.commit_object(tree, &parent_oids, message, author, committer)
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
        if author.email.is_empty() || committer.email.is_empty() {
            let author_header = commit_signature_header(author)?;
            let committer_header = commit_signature_header(committer)?;
            if message.contains('\0') {
                return Err(GitRepositoryError::Reference(error_details(
                    git2::Error::from_str("commit message contains a NUL byte"),
                )));
            }
            let mut contents = format!("tree {}\n", tree.id());
            for parent in parent_oids {
                contents.push_str(&format!("parent {parent}\n"));
            }
            contents.push_str(&format!(
                "author {author_header}committer {committer_header}\n"
            ));
            contents.push_str(message);
            self.require_commit_allowed()?;
            return self
                ._repository
                .odb()
                .and_then(|odb| odb.write(git2::ObjectType::Commit, contents.as_bytes()))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)));
        }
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

    pub fn synchronize_cacheinfo(
        &self,
        updates: &[(PathBuf, Option<(i32, Oid)>)],
    ) -> Result<(), GitRepositoryError> {
        for (path, update) in updates {
            validate_repository_relative_path(path)?;
            if update.is_some_and(|(mode, _)| mode <= 0) {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "InvalidMode".to_owned(),
                    message: "index mode must be positive".to_owned(),
                }));
            }
        }
        let mut index = self
            ._repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        // Apply removals before upserts so case-only renames on case-insensitive indices never
        // delete the newly added casing.
        for (path, update) in updates {
            if update.is_some() {
                continue;
            }
            let Some(path) = path.to_str() else {
                return Err(GitRepositoryError::NonUtf8Path);
            };
            let path_ref = Path::new(path);
            let has_entry = (0..=3).any(|stage| index.get_path(path_ref, stage).is_some());
            if has_entry {
                index
                    .remove_path(path_ref)
                    .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            }
        }
        for (path, update) in updates {
            let Some((mode, oid)) = update else {
                continue;
            };
            let Some(path) = path.to_str() else {
                return Err(GitRepositoryError::NonUtf8Path);
            };
            let path_ref = Path::new(path);
            let prior_entry = index.get_path(path_ref, 0);
            let has_entry = (0..=3).any(|stage| index.get_path(path_ref, stage).is_some());
            if has_entry {
                index
                    .remove_path(path_ref)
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
                id: *oid,
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            });
            if entry.id != *oid {
                entry.ctime = git2::IndexTime::new(0, 0);
                entry.mtime = git2::IndexTime::new(0, 0);
                entry.file_size = 0;
            }
            entry.id = *oid;
            entry.mode = *mode as u32;
            entry.flags &= !0x3000;
            entry.path = path.as_bytes().to_vec();
            index
                .add(&entry)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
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
        // Prepare native metadata before a cleaner can change the worktree.
        // A separate handle keeps failed conversion out of this repository's cached index.
        let staging_repository = open_native_repository(self._repository.path())
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut staging_index = staging_repository
            .index()
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        staging_index
            .add_path(path)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        let mut entry = staging_index.get_path(path, 0).ok_or_else(|| {
            index_input_error("staging succeeded without creating an index entry")
        })?;
        if entry.mode & 0o170000 == 0o100000 {
            let bytes = self
                .read_worktree_bytes(path)?
                .ok_or_else(|| index_input_error("worktree file disappeared while staging"))?;
            let bytes = self.clean_worktree_form(path, &bytes)?;
            entry.id = self
                ._repository
                .blob(&bytes)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        index
            .add(&entry)
            .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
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

fn sparse_reset_path_selected(
    path: &[u8],
    mode: u32,
    patterns: &[gix_glob::Pattern],
    case: gix_glob::pattern::Case,
) -> bool {
    let mut selected = false;
    for end in path
        .iter()
        .enumerate()
        .filter_map(|(index, byte)| (*byte == b'/').then_some(index))
        .chain(std::iter::once(path.len()))
    {
        let prefix = &path[..end];
        let basename = prefix
            .iter()
            .rposition(|byte| *byte == b'/')
            .map(|index| index + 1);
        if let Some(pattern) = patterns.iter().rev().find(|pattern| {
            pattern.matches_repo_relative_path(
                prefix.as_bstr(),
                basename,
                Some(end < path.len() || mode == 0o160000),
                case,
                gix_glob::wildmatch::Mode::NO_MATCH_SLASH_LITERAL,
            )
        }) {
            selected = !pattern.is_negative();
        }
    }
    selected
}

fn validate_sparse_checkout_paths<'a>(
    paths: &'a [&'a str],
) -> Result<Vec<&'a str>, GitRepositoryError> {
    if paths.is_empty() {
        return Err(index_input_error("sparse checkout paths must not be empty"));
    }

    let mut selected = BTreeSet::new();
    for path in paths {
        if path
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
            || path.contains('\\')
            || path.contains('\0')
        {
            return Err(index_input_error(
                "sparse checkout paths must be non-empty repository-relative directories",
            ));
        }
        selected.insert(*path);
    }
    Ok(selected.into_iter().collect())
}

fn sparse_checkout_patterns(paths: &[&str]) -> String {
    let mut patterns = String::from("/*\n!/*/\n");
    let mut directories = BTreeSet::new();
    for path in paths {
        directories.insert(*path);
        let mut ancestor = *path;
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            directories.insert(parent);
            ancestor = parent;
        }
    }
    for directory in directories {
        if paths.iter().any(|path| {
            directory
                .strip_prefix(path)
                .is_some_and(|suffix| suffix.starts_with('/'))
        }) {
            continue;
        }
        patterns.push('/');
        patterns.push_str(directory);
        patterns.push_str("/\n");
        if !paths.contains(&directory) {
            patterns.push_str("!/");
            patterns.push_str(directory);
            patterns.push_str("/*/\n");
        }
    }
    patterns
}

fn sparse_checkout_entry_selected(path: &[u8], selected: &[&str]) -> bool {
    let Some(separator) = path.iter().rposition(|byte| *byte == b'/') else {
        return true;
    };
    let parent = &path[..separator];
    selected.iter().any(|directory| {
        let directory = directory.as_bytes();
        parent == directory
            || parent
                .strip_prefix(directory)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
            || directory
                .strip_prefix(parent)
                .is_some_and(|suffix| suffix.starts_with(b"/"))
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

fn proven_worktree_path_matches(
    input: &Path,
    registered: &Path,
    input_canonical: Option<&Path>,
) -> Result<bool, GitRepositoryError> {
    match registered.canonicalize() {
        Ok(registered) => Ok(input_canonical.is_some_and(|input| input == registered.as_path())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if input_canonical.is_some() {
                return Ok(false);
            }
            lexical_worktree_path_matches(input, registered)
        }
        Err(error) => worktree_path_resolution_error(input, registered, error),
    }
}

fn lexical_worktree_path_matches(
    input: &Path,
    registered: &Path,
) -> Result<bool, GitRepositoryError> {
    match (std::path::absolute(input), std::path::absolute(registered)) {
        (Ok(input), Ok(registered)) => Ok(input == registered),
        (Err(error), _) | (_, Err(error)) => Err(GitRepositoryError::Reference(GitErrorDetails {
            code: format!("Io({:?})", error.kind()),
            message: format!(
                "could not resolve lexical worktree paths {} and {}: {error}",
                input.display(),
                registered.display()
            ),
        })),
    }
}

fn worktree_path_resolution_error(
    input: &Path,
    registered: &Path,
    error: std::io::Error,
) -> Result<bool, GitRepositoryError> {
    Err(GitRepositoryError::Reference(GitErrorDetails {
        code: format!("Io({:?})", error.kind()),
        message: format!(
            "could not resolve worktree paths {} and {}: {error}",
            input.display(),
            registered.display()
        ),
    }))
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
thread_local! {
    static TEST_BEFORE_INDEX_LOCK_HOOK:
        RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static TEST_FAIL_INDEX_PUBLISH: RefCell<bool> = const { RefCell::new(false) };
    static TEST_FAIL_REF_COMMIT: RefCell<bool> = const { RefCell::new(false) };
}

#[cfg(test)]
struct TestFailIndexPublishGuard {
    previous: bool,
}

#[cfg(test)]
impl TestFailIndexPublishGuard {
    fn arm() -> Self {
        let previous = TEST_FAIL_INDEX_PUBLISH.with(|flag| flag.replace(true));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestFailIndexPublishGuard {
    fn drop(&mut self) {
        TEST_FAIL_INDEX_PUBLISH.with(|flag| {
            flag.replace(self.previous);
        });
    }
}

#[cfg(test)]
fn take_test_fail_index_publish() -> bool {
    TEST_FAIL_INDEX_PUBLISH.with(|flag| flag.replace(false))
}

#[cfg(test)]
struct TestFailRefCommitGuard {
    previous: bool,
}

#[cfg(test)]
impl TestFailRefCommitGuard {
    fn arm() -> Self {
        let previous = TEST_FAIL_REF_COMMIT.with(|flag| flag.replace(true));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestFailRefCommitGuard {
    fn drop(&mut self) {
        TEST_FAIL_REF_COMMIT.with(|flag| {
            flag.replace(self.previous);
        });
    }
}

#[cfg(test)]
fn take_test_fail_ref_commit() -> bool {
    TEST_FAIL_REF_COMMIT.with(|flag| flag.replace(false))
}

#[cfg(test)]
pub(crate) struct TestBeforeIndexLockHookGuard {
    previous: Option<Box<dyn FnOnce()>>,
}

#[cfg(test)]
impl TestBeforeIndexLockHookGuard {
    pub(crate) fn new(hook: impl FnOnce() + 'static) -> Self {
        let previous =
            TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| stored.replace(Some(Box::new(hook))));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for TestBeforeIndexLockHookGuard {
    fn drop(&mut self) {
        TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| {
            stored.replace(self.previous.take());
        });
    }
}

#[cfg(test)]
fn run_test_before_index_lock_hook() {
    TEST_BEFORE_INDEX_LOCK_HOOK.with(|stored| {
        if let Some(hook) = stored.borrow_mut().take() {
            hook();
        }
    });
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

// Align transport/checkout detail cadence with the 80 ms terminal spinner interval
// so large packs (e.g. 11.19M objects on odsp-web) do not flood the progress channel.
const PROGRESS_DETAIL_INTERVAL: Duration = Duration::from_millis(100);

fn format_byte_size(bytes: usize) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let value = bytes as f64;
    if value >= GIB {
        format!("{:.2} GB", value / GIB)
    } else if value >= MIB {
        format!("{:.1} MB", value / MIB)
    } else if value >= KIB {
        format!("{:.0} KB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn format_progress_percent(completed: usize, total: usize) -> Option<u8> {
    if total == 0 {
        return None;
    }
    // Floor so progress never reports 100% until completed reaches total.
    let clamped = completed.min(total) as u128;
    Some(((clamped * 100) / (total as u128)) as u8)
}

fn format_progress_count(
    label: &str,
    completed: usize,
    total: usize,
    detail: Option<String>,
) -> String {
    match (format_progress_percent(completed, total), detail) {
        (Some(percent), Some(extra)) => {
            format!("{label} {completed}/{total} ({percent}%, {extra})")
        }
        (Some(percent), None) => format!("{label} {completed}/{total} ({percent}%)"),
        (None, Some(extra)) => format!("{label} {completed}/{total} ({extra})"),
        (None, None) => format!("{label} {completed}/{total}"),
    }
}

fn attach_transport_progress_callbacks(
    callbacks: &mut RemoteCallbacks<'static>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) {
    let sideband_trace = trace.clone();
    callbacks.sideband_progress(move |data| {
        let text = String::from_utf8_lossy(data);
        for segment in text.split(['\r', '\n']) {
            let trimmed = segment.trim();
            if !trimmed.is_empty() {
                crate::progress::detail(format!("remote: {trimmed}"));
                if let Some(trace) = &sideband_trace {
                    trace.sideband(data.len(), trimmed);
                }
            }
        }
        true
    });

    let transfer_trace = trace.clone();
    let mut last_emitted: Option<Instant> = None;
    let mut last_traced: Option<Instant> = None;
    let mut last_stage: u8 = 0;
    let mut last_traced_stage: u8 = 0;
    callbacks.transfer_progress(move |stats| {
        let total_objects = stats.total_objects();
        let received_objects = stats.received_objects();
        let indexed_objects = stats.indexed_objects();
        let total_deltas = stats.total_deltas();
        let indexed_deltas = stats.indexed_deltas();
        let stage: u8 = if total_deltas > 0 && received_objects == total_objects {
            2
        } else if total_deltas == 0
            && total_objects > 0
            && received_objects == total_objects
            && indexed_objects > 0
        {
            3
        } else {
            1
        };
        let done = (stage == 1 && total_objects > 0 && received_objects == total_objects)
            || (stage == 2 && total_deltas > 0 && indexed_deltas == total_deltas)
            || (stage == 3 && total_objects > 0 && indexed_objects == total_objects);
        let now = Instant::now();
        let should_emit = done
            || stage != last_stage
            || last_emitted
                .map(|previous| now.duration_since(previous) >= PROGRESS_DETAIL_INTERVAL)
                .unwrap_or(true);
        if should_emit {
            last_emitted = Some(now);
            last_stage = stage;
            let message = if stage == 2 {
                format_progress_count("Resolving deltas", indexed_deltas, total_deltas, None)
            } else if stage == 3 {
                format_progress_count("Indexing objects", indexed_objects, total_objects, None)
            } else {
                format_progress_count(
                    "Receiving objects",
                    received_objects,
                    total_objects,
                    Some(format_byte_size(stats.received_bytes())),
                )
            };
            crate::progress::detail(message);
        }
        if let Some(trace) = &transfer_trace {
            let should_trace = done
                || stage != last_traced_stage
                || last_traced
                    .map(|previous| {
                        now.duration_since(previous)
                            >= crate::transport_trace::TRACE_PROGRESS_INTERVAL
                    })
                    .unwrap_or(true);
            if should_trace {
                last_traced = Some(now);
                last_traced_stage = stage;
                trace.transfer_progress(&stats);
            }
        }
        true
    });

    if let Some(push_trace) = trace {
        let mut last_push_traced: Option<Instant> = None;
        callbacks.push_transfer_progress(move |current, total, bytes| {
            let now = Instant::now();
            let done = total > 0 && current == total;
            let should_trace = done
                || last_push_traced
                    .map(|previous| {
                        now.duration_since(previous)
                            >= crate::transport_trace::TRACE_PROGRESS_INTERVAL
                    })
                    .unwrap_or(true);
            if should_trace {
                last_push_traced = Some(now);
                push_trace.push_transfer_progress(current, total, bytes);
            }
        });
    }
}

fn removable_directory_path(path: &Path) -> PathBuf {
    // On Windows with LongPathsEnabled=0, canonicalize produces a \\?\ verbatim path so
    // recursive removal succeeds even when checked-out files exceed MAX_PATH.
    #[cfg(windows)]
    {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn create_clone_staging_dir(destination: &Path) -> Result<PathBuf, GitRepositoryError> {
    let absolute_destination = std::path::absolute(destination).map_err(|error| {
        GitRepositoryError::Remote(GitErrorDetails {
            code: "CloneStagingFailed".to_owned(),
            message: format!(
                "could not resolve clone destination '{}': {error}",
                destination.display()
            ),
        })
    })?;
    let parent = absolute_destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "CloneStagingFailed".to_owned(),
                message: format!(
                    "could not create parent directory '{}': {error}",
                    parent.display()
                ),
            })
        })?;
    }
    loop {
        let candidate = parent.join(format!(".sd-clone-staging-{}", uuid::Uuid::new_v4()));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "CloneStagingFailed".to_owned(),
                    message: format!(
                        "could not create clone staging directory '{}': {error}",
                        candidate.display()
                    ),
                }));
            }
        }
    }
}

fn cleanup_staging_dir(staging: &Path) {
    let target = removable_directory_path(staging);
    if target.exists() {
        let _ = std::fs::remove_dir_all(&target);
    }
}

fn publish_staged_clone(staging: &Path, destination: &Path) -> Result<(), GitRepositoryError> {
    if !destination.exists() {
        return std::fs::rename(staging, destination).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "ClonePublishFailed".to_owned(),
                message: format!(
                    "could not publish cloned repository to '{}': {error}",
                    destination.display()
                ),
            })
        });
    }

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
    drop(entries);

    // Removing the empty target first lets the OS reject a concurrent file creation atomically.
    match std::fs::remove_dir(destination) {
        Ok(()) => std::fs::rename(staging, destination).map_err(|error| {
            GitRepositoryError::Remote(GitErrorDetails {
                code: "ClonePublishFailed".to_owned(),
                message: format!(
                    "could not publish cloned repository to '{}': {error}",
                    destination.display()
                ),
            })
        }),
        Err(remove_error) => {
            let mut recheck = std::fs::read_dir(destination).map_err(|error| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "CloneDestinationRead".to_owned(),
                    message: format!(
                        "could not inspect clone destination '{}': {error}",
                        destination.display()
                    ),
                })
            })?;
            if recheck.next().is_some() {
                return Err(GitRepositoryError::Remote(GitErrorDetails {
                    code: "NonEmptyCloneDestination".to_owned(),
                    message: format!(
                        "clone destination '{}' exists and is not an empty directory",
                        destination.display()
                    ),
                }));
            }
            drop(recheck);

            // Fallback for empty directories that cannot be removed directly (e.g. CWD or mount point):
            // move only staged entries and roll back strictly those moved entries on failure.
            let staged_entries = std::fs::read_dir(staging).map_err(|error| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "ClonePublishFailed".to_owned(),
                    message: format!(
                        "could not read clone staging directory '{}': {error} (after {remove_error})",
                        staging.display()
                    ),
                })
            })?;
            let mut moved = Vec::new();
            for entry in staged_entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        rollback_moved_entries(&moved);
                        return Err(GitRepositoryError::Remote(GitErrorDetails {
                            code: "ClonePublishFailed".to_owned(),
                            message: format!(
                                "could not read clone staging entry in '{}': {error}",
                                staging.display()
                            ),
                        }));
                    }
                };
                let target = destination.join(entry.file_name());
                if target.exists() {
                    rollback_moved_entries(&moved);
                    return Err(GitRepositoryError::Remote(GitErrorDetails {
                        code: "NonEmptyCloneDestination".to_owned(),
                        message: format!(
                            "clone destination '{}' exists and is not an empty directory",
                            destination.display()
                        ),
                    }));
                }
                if let Err(error) = std::fs::rename(entry.path(), &target) {
                    rollback_moved_entries(&moved);
                    return Err(GitRepositoryError::Remote(GitErrorDetails {
                        code: "ClonePublishFailed".to_owned(),
                        message: format!(
                            "could not publish clone entry '{}' into '{}': {error}",
                            entry.file_name().to_string_lossy(),
                            destination.display()
                        ),
                    }));
                }
                moved.push(target);
            }
            cleanup_staging_dir(staging);
            Ok(())
        }
    }
}

fn rollback_moved_entries(moved: &[PathBuf]) {
    for path in moved {
        let target = removable_directory_path(path);
        if target.is_dir() {
            let _ = std::fs::remove_dir_all(&target);
        } else if target.exists() {
            let _ = std::fs::remove_file(&target);
        }
    }
}

#[cfg(windows)]
fn configure_windows_longpaths_for_new_repository(
    repository: &Repository,
) -> Result<(), GitRepositoryError> {
    // libgit2 already prefixes Win32 paths with \\?\, but rejects paths over MAX_PATH unless
    // core.longpaths is true. Persist it in the new repo config unless the user opted out.
    let config = repository
        .config()
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    match config.get_bool("core.longpaths") {
        Ok(false) => return Ok(()),
        Ok(true) => {}
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(GitRepositoryError::Config(error_details(error))),
    }
    let mut local = config
        .open_level(git2::ConfigLevel::Local)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    local
        .set_bool("core.longpaths", true)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    Ok(())
}

fn clone_single_branch_into(
    url: &str,
    destination: &Path,
    provider: Option<GitCredentialProvider>,
    branch: Option<&str>,
    depth: Option<i32>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> Result<(), GitRepositoryError> {
    let repository = Repository::init(destination)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    #[cfg(windows)]
    configure_windows_longpaths_for_new_repository(&repository)?;
    crate::pack_indexer::install_parallel_pack_indexer(&repository)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    let mut remote = repository
        .remote("origin", url)
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;

    // Fetch only the requested branch (or remote HEAD) with autotags disabled so large
    // remotes with tens of thousands of branches and tags do not stall upload-pack.
    let explicit_refspec =
        branch.map(|name| format!("+refs/heads/{name}:refs/remotes/origin/{name}"));
    let refspecs: [&str; 1] = match &explicit_refspec {
        Some(spec) => [spec.as_str()],
        None => ["HEAD"],
    };
    if let Some(trace) = &trace {
        trace.operation_start(
            "clone",
            Some(url),
            Some("origin"),
            branch,
            &refspecs,
            Some("none"),
        );
    }
    let reflog_message = format!("clone: from {url}");
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let build_options = || {
        let mut options = FetchOptions::new();
        options
            .download_tags(git2::AutotagOption::None)
            .remote_callbacks(authentication_callbacks(
                provider.clone(),
                Rc::clone(&failure),
                None,
                trace.clone(),
            ));
        if let Some(depth) = depth {
            options.depth(depth);
        }
        options
    };

    let mut options = build_options();
    let result = remote.fetch(&refspecs, Some(&mut options), Some(&reflog_message));
    #[cfg(windows)]
    let handled_winhttp = if let Some(provider) = &provider {
        if let Some(header) = winhttp_compatibility_header(&result, Some(url), provider, &failure)?
        {
            if let Some(trace) = &trace {
                trace.winhttp_retry(Some(url));
            }
            remote
                .disconnect()
                .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
            let mut retry_options = build_options();
            retry_options
                .custom_headers(&[header.as_str()])
                .follow_redirects(git2::RemoteRedirect::None);
            map_winhttp_compatibility_result(
                remote.fetch(&refspecs, Some(&mut retry_options), Some(&reflog_message)),
                Rc::clone(&failure),
            )?;
            true
        } else {
            false
        }
    } else {
        false
    };
    #[cfg(not(windows))]
    let handled_winhttp = false;
    if !handled_winhttp {
        map_authentication_result(result, failure)?;
    }

    let heads = remote
        .list()
        .map_err(|error| GitRepositoryError::Remote(error_details(error)))?;
    let default_branch = remote
        .default_branch()
        .ok()
        .and_then(|name| name.as_str().ok().map(str::to_owned));
    if let Some(trace) = &trace {
        let head_refs = heads
            .iter()
            .filter(|head| head.name().starts_with("refs/heads/"))
            .count();
        let tag_refs = heads
            .iter()
            .filter(|head| head.name().starts_with("refs/tags/"))
            .count();
        trace.refs_advertised(heads.len(), head_refs, tag_refs, default_branch.as_deref());
    }
    if heads.is_empty() {
        if let Some(requested) = branch {
            repository
                .set_head(&format!("refs/heads/{requested}"))
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        }
        return Ok(());
    }

    if let Some(requested) = branch {
        let tracking_ref = format!("refs/remotes/origin/{requested}");
        let target_oid = repository
            .find_reference(&tracking_ref)
            .map_err(|_| {
                GitRepositoryError::Remote(GitErrorDetails {
                    code: "RemoteBranchNotFound".to_owned(),
                    message: format!("remote branch '{requested}' not found"),
                })
            })?
            .target()
            .ok_or_else(|| {
                GitRepositoryError::Reference(GitErrorDetails {
                    code: "UnresolvedRemoteBranch".to_owned(),
                    message: format!("remote branch '{requested}' has no target commit"),
                })
            })?;
        configure_cloned_branch(&repository, requested, target_oid, &reflog_message)?;
    } else {
        let head_oid = heads
            .iter()
            .find(|head| head.name() == "HEAD")
            .map(|head| head.oid());
        if let Some(short_branch) = default_branch
            .as_deref()
            .and_then(|full| full.strip_prefix("refs/heads/"))
        {
            let full_ref = format!("refs/heads/{short_branch}");
            let target_oid = heads
                .iter()
                .find(|head| head.name() == full_ref)
                .map(|head| head.oid())
                .or(head_oid)
                .ok_or_else(|| {
                    GitRepositoryError::Remote(GitErrorDetails {
                        code: "MissingRemoteHead".to_owned(),
                        message: format!("remote default branch '{short_branch}' has no target"),
                    })
                })?;
            let tracking_ref = format!("refs/remotes/origin/{short_branch}");
            repository
                .reference(&tracking_ref, target_oid, true, &reflog_message)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            repository
                .reference_symbolic(
                    "refs/remotes/origin/HEAD",
                    &tracking_ref,
                    true,
                    &reflog_message,
                )
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            configure_cloned_branch(&repository, short_branch, target_oid, &reflog_message)?;
        } else if let Some(target_oid) = head_oid {
            repository
                .set_head_detached(target_oid)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        } else {
            return Ok(());
        }
    }

    crate::parallel_checkout::checkout_fresh_clone_head(&repository, trace)?;
    Ok(())
}

fn configure_cloned_branch(
    repository: &Repository,
    branch: &str,
    target_oid: Oid,
    reflog_message: &str,
) -> Result<(), GitRepositoryError> {
    let local_ref = format!("refs/heads/{branch}");
    repository
        .reference(&local_ref, target_oid, true, reflog_message)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    let mut config = repository
        .config()
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    config
        .set_str(&format!("branch.{branch}.remote"), "origin")
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    config
        .set_str(&format!("branch.{branch}.merge"), &local_ref)
        .map_err(|error| GitRepositoryError::Config(error_details(error)))?;
    repository
        .set_head(&local_ref)
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    Ok(())
}

fn authentication_callbacks(
    provider: Option<Rc<RefCell<GitCredentialProvider>>>,
    failure: Rc<RefCell<Option<GitErrorDetails>>>,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> RemoteCallbacks<'static> {
    let mut callbacks = RemoteCallbacks::new();
    attach_transport_progress_callbacks(&mut callbacks, trace.clone());
    if let Some(provider) = provider {
        let failure = Rc::clone(&failure);
        let cred_trace = trace.clone();
        callbacks.credentials(move |url, username, allowed_types| {
            let credential = provider
                .borrow_mut()
                .provide_details(url, username, allowed_types)
                .and_then(|credential| credential.to_libgit_credential_details());
            match credential {
                Ok(credential) => {
                    if let Some(trace) = &cred_trace {
                        trace.credentials_callback(
                            url,
                            username.is_some(),
                            allowed_types.bits(),
                            "provided",
                            None,
                        );
                    }
                    Ok(credential)
                }
                Err(details) => {
                    if let Some(trace) = &cred_trace {
                        trace.credentials_callback(
                            url,
                            username.is_some(),
                            allowed_types.bits(),
                            "error",
                            Some(&details.code),
                        );
                    }
                    *failure.borrow_mut() = Some(details);
                    Err(git2::Error::from_str("remote authentication failed"))
                }
            }
        });
    }
    let mut certificate_handler_registered = false;
    if let Some(trust) = trust {
        let cert_trace = trace.clone();
        callbacks.certificate_check(move |certificate, host| {
            match trust.check(certificate, host) {
                Ok(status) => {
                    if let Some(trace) = &cert_trace {
                        trace.certificate_check(host, "ok");
                    }
                    Ok(status)
                }
                Err(details) => {
                    if let Some(trace) = &cert_trace {
                        trace.certificate_check(host, "error");
                    }
                    *failure.borrow_mut() = Some(details);
                    Err(git2::Error::from_str("SSH host verification failed"))
                }
            }
        });
        certificate_handler_registered = true;
    }
    #[cfg(test)]
    if !certificate_handler_registered && test_https_certificate_pin_is_active() {
        let pin_trace = trace.clone();
        callbacks.certificate_check(move |certificate, host| {
            let matches_pin = TEST_HTTPS_CERTIFICATE_PIN.with(|pin| {
                pin.borrow().as_ref().is_some_and(|pin| {
                    pin.host == host
                        && certificate.as_x509().is_some_and(|certificate| {
                            certificate.data() == pin.certificate_der.as_slice()
                        })
                })
            });
            if matches_pin {
                if let Some(trace) = &pin_trace {
                    trace.certificate_check(host, "ok");
                }
                Ok(git2::CertificateCheckStatus::CertificateOk)
            } else {
                if let Some(trace) = &pin_trace {
                    trace.certificate_check(host, "error");
                }
                Err(git2::Error::from_str("test HTTPS certificate pin mismatch"))
            }
        });
        certificate_handler_registered = true;
    }
    if !certificate_handler_registered {
        if let Some(cert_trace) = trace {
            // Return CertificatePassthrough so libgit2 preserves native OS/TLS
            // certificate verification while still recording the handshake host.
            callbacks.certificate_check(move |_, host| {
                cert_trace.certificate_check(host, "passthrough");
                Ok(git2::CertificateCheckStatus::CertificatePassthrough)
            });
        }
    }
    callbacks
}

fn is_https_remote_url(url: &str) -> bool {
    match url.split_once("://") {
        Some((scheme, _)) => scheme.eq_ignore_ascii_case("https"),
        None => false,
    }
}

fn is_ssh_remote_url(url: &str) -> bool {
    if let Some((scheme, _)) = url.split_once("://") {
        return matches!(
            scheme.to_ascii_lowercase().as_str(),
            "ssh" | "git+ssh" | "ssh+git"
        );
    }
    match url.split_once(':') {
        Some((host, _)) => {
            !host.is_empty()
                && !host.contains('/')
                && !(cfg!(windows) && host.len() == 1 && host.as_bytes()[0].is_ascii_alphabetic())
        }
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
    remote_name: &str,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> Result<(), GitRepositoryError> {
    let remote_url = remote.url().ok().map(str::to_owned);
    if let Some(trace) = &trace {
        trace.operation_start(
            "fetch",
            remote_url.as_deref(),
            Some(remote_name),
            None,
            refspecs,
            None,
        );
    }
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let callbacks =
        authentication_callbacks(provider.clone(), Rc::clone(&failure), trust, trace.clone());
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks);
    let result = remote.fetch(refspecs, Some(&mut options), None);
    let final_result = (|| -> Result<(), GitRepositoryError> {
        #[cfg(windows)]
        if let Some(provider) = &provider {
            if let Some(header) = winhttp_compatibility_header(
                &result,
                remote
                    .url()
                    .map(Some)
                    .map_err(|error| GitRepositoryError::Remote(error_details(error)))?,
                provider,
                &failure,
            )? {
                if let Some(trace) = &trace {
                    trace.winhttp_retry(remote_url.as_deref());
                }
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
        }
        map_authentication_result(result, failure)
    })();
    if let Some(trace) = &trace {
        if final_result.is_ok() {
            if let Ok(heads) = remote.list() {
                let head_refs = heads
                    .iter()
                    .filter(|head| head.name().starts_with("refs/heads/"))
                    .count();
                let tag_refs = heads
                    .iter()
                    .filter(|head| head.name().starts_with("refs/tags/"))
                    .count();
                let default_branch = remote
                    .default_branch()
                    .ok()
                    .and_then(|name| name.as_str().ok().map(str::to_owned));
                trace.refs_advertised(heads.len(), head_refs, tag_refs, default_branch.as_deref());
            }
        }
        match &final_result {
            Ok(()) => trace.operation_end("fetch", None),
            Err(error) => trace.operation_end("fetch", Some(&error.to_string())),
        }
    }
    final_result
}

struct PushGuards {
    lease: Option<(String, Oid)>,
    pinned_dst: Option<(String, Oid)>,
}

fn push_remote_with_provider(
    remote: &mut git2::Remote<'_>,
    remote_name: &str,
    refspecs: &[&str],
    provider: Option<GitCredentialProvider>,
    guards: PushGuards,
    trust: Option<ssh_transport::SshTrust>,
    trace: Option<std::sync::Arc<crate::transport_trace::TransportTrace>>,
) -> Result<(), GitRepositoryError> {
    let PushGuards { lease, pinned_dst } = guards;
    let remote_url = remote
        .pushurl()
        .ok()
        .flatten()
        .or_else(|| remote.url().ok())
        .map(str::to_owned);
    if let Some(trace) = &trace {
        trace.operation_start(
            "push",
            remote_url.as_deref(),
            Some(remote_name),
            None,
            refspecs,
            None,
        );
    }
    let failure = Rc::new(RefCell::new(None));
    let provider = provider.map(|provider| Rc::new(RefCell::new(provider)));
    let mut callbacks =
        authentication_callbacks(provider.clone(), Rc::clone(&failure), trust, trace.clone());
    let ref_trace = trace.clone();
    callbacks.push_update_reference(move |reference, status| {
        if let Some(trace) = &ref_trace {
            trace.push_update_reference(reference, status);
        }
        match status {
            Some(status) => Err(git2::Error::from_str(&format!(
                "push to '{reference}' rejected: {status}"
            ))),
            None => Ok(()),
        }
    });
    if lease.is_some() || pinned_dst.is_some() {
        callbacks.push_negotiation(move |updates| {
            let mut saw_pinned_target = false;
            for update in updates {
                let dst_ref = update.dst_refname()?;
                if let Some((ref target_ref, expected)) = lease {
                    if dst_ref == target_ref && update.src() != expected {
                        return Err(git2::Error::from_str(&format!(
                            "{target_ref} moved since it was fetched; the lease refused the force"
                        )));
                    }
                }
                if let Some((ref target_ref, expected_dst)) = pinned_dst {
                    if dst_ref == target_ref {
                        saw_pinned_target = true;
                        if update.dst() != expected_dst {
                            return Err(git2::Error::from_str(&format!(
                                "local source ref moved before push; expected {expected_dst}, found {}; rerun sd push",
                                update.dst()
                            )));
                        }
                    }
                }
            }
            if let Some((ref target_ref, expected_dst)) = pinned_dst {
                if !saw_pinned_target {
                    return Err(git2::Error::from_str(&format!(
                        "local source ref moved before push; expected update to {target_ref} at {expected_dst}; rerun sd push"
                    )));
                }
            }
            Ok(())
        });
    }
    let mut options = PushOptions::new();
    options.remote_callbacks(callbacks);
    let result = remote.push(refspecs, Some(&mut options));
    let final_result = (|| -> Result<(), GitRepositoryError> {
        #[cfg(windows)]
        if let Some(provider) = &provider {
            if let Some(header) = winhttp_compatibility_header(
                &result,
                remote
                    .pushurl()
                    .and_then(|push_url| match push_url {
                        Some(url) => Ok(Some(url)),
                        None => remote.url().map(Some),
                    })
                    .map_err(|error| GitRepositoryError::Remote(error_details(error)))?,
                provider,
                &failure,
            )? {
                if let Some(trace) = &trace {
                    trace.winhttp_retry(remote_url.as_deref());
                }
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
        }
        map_authentication_result(result, failure)
    })();
    if let Some(trace) = &trace {
        match &final_result {
            Ok(()) => trace.operation_end("push", None),
            Err(error) => trace.operation_end("push", Some(&error.to_string())),
        }
    }
    final_result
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

fn write_index_backup(path: &Path, bytes: &[u8]) -> Result<(), GitRepositoryError> {
    let mut backup = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| index_file_error(path, error))?;
    backup
        .write_all(bytes)
        .and_then(|()| backup.sync_all())
        .map_err(|error| index_file_error(path, error))
}

fn write_index_transaction<T, E>(
    git_dir: &Path,
    edit: impl FnOnce(&Path, &[u8]) -> Result<T, E>,
) -> Result<T, E>
where
    E: From<GitRepositoryError> + fmt::Display,
{
    let index_path = git_dir.join("index");
    let lock_path = git_dir.join("index.lock");
    let (mut lock, lock_owner) =
        crate::locks::acquire_git_index_lock(&lock_path).map_err(|error| match error {
            crate::locks::GitIndexAcquireError::Locked(message) => {
                GitRepositoryError::Index(GitErrorDetails {
                    code: "Locked".to_owned(),
                    message,
                })
            }
            crate::locks::GitIndexAcquireError::Io { path, source } => {
                index_file_error(&path, source)
            }
        })?;
    let temporary_dir = git_dir.join(format!("index.doctor-{}.tmp", uuid::Uuid::new_v4()));
    let temporary_index = temporary_dir.join("index");
    let mut owns_temporary_dir = false;
    // libgit2 replaces the index it writes. Keep that replacement inside our
    // private directory, not on Git's lock pathname, which excludes other writers.
    let write: Result<T, E> = (|| {
        let bytes = match std::fs::read(&index_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(index_file_error(&index_path, error).into()),
        };
        std::fs::create_dir(&temporary_dir)
            .map_err(|error| index_file_error(&temporary_dir, error))?;
        owns_temporary_dir = true;
        if let Some(bytes) = &bytes {
            std::fs::write(&temporary_index, bytes)
                .map_err(|error| index_file_error(&temporary_index, error))?;
        } else {
            let mut index = git2::Index::open(&temporary_index)
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
            index
                .write()
                .map_err(|error| GitRepositoryError::Index(error_details(error)))?;
        }
        let value = edit(&temporary_index, bytes.as_deref().unwrap_or(&[]))?;
        let mut completed = std::fs::File::open(&temporary_index)
            .map_err(|error| index_file_error(&temporary_index, error))?;
        std::io::copy(&mut completed, &mut lock)
            .and_then(|_| lock.sync_all())
            .map_err(|error| index_file_error(&lock_path, error))?;
        Ok(value)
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
    let publish = write.and_then(|value| {
        if !cleanup_errors.is_empty() {
            return Err(index_input_error("temporary index cleanup failed").into());
        }
        #[cfg(test)]
        if take_test_fail_index_publish() {
            return Err(index_input_error("injected index publish failure").into());
        }
        std::fs::rename(&lock_path, &index_path)
            .map_err(|error| index_file_error(&index_path, error))?;
        crate::locks::release_git_lock_owner(&lock_path, &lock_owner.token);
        Ok(value)
    });
    match publish {
        Ok(value) => Ok(value),
        Err(error) => {
            if let Err(cleanup) = crate::locks::remove_owned_git_index_lock(&lock_path, &lock_owner)
            {
                cleanup_errors.push(format!("{}: {cleanup}", lock_path.display()));
            }
            crate::locks::release_git_lock_owner(&lock_path, &lock_owner.token);
            if !cleanup_errors.is_empty() {
                return Err(GitRepositoryError::Index(GitErrorDetails {
                    code: "IndexWriteCleanup".to_owned(),
                    message: format!("{error}; cleanup failed: {}", cleanup_errors.join(", ")),
                })
                .into());
            }
            Err(error)
        }
    }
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

fn file_history_error(message: &str) -> GitRepositoryError {
    GitRepositoryError::InvalidInput(GitErrorDetails {
        code: "FileHistory".to_owned(),
        message: message.to_owned(),
    })
}

fn merge_file_history_selections(
    selections: Vec<FileHistorySelection>,
) -> Vec<FileHistorySelection> {
    let mut paths: BTreeMap<String, Option<Vec<std::ops::Range<usize>>>> = BTreeMap::new();
    for selection in selections {
        match paths.entry(selection.path) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(selection.ranges);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                if let (Some(existing), Some(ranges)) = (entry.get_mut(), selection.ranges) {
                    existing.extend(ranges);
                }
            }
        }
    }
    paths
        .into_iter()
        .map(|(path, ranges)| FileHistorySelection {
            path,
            ranges: ranges.map(|mut ranges| {
                ranges.sort_by_key(|range| (range.start, range.end));
                let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
                for range in ranges {
                    if let Some(previous) = merged.last_mut().filter(|old| old.end >= range.start) {
                        previous.end = previous.end.max(range.end);
                    } else {
                        merged.push(range);
                    }
                }
                merged
            }),
        })
        .collect()
}

fn literal_occurrences(bytes: &[u8], needle: &[u8]) -> usize {
    let mut count = 0;
    let mut rest = bytes;
    while let Some(start) = rest.windows(needle.len()).position(|part| part == needle) {
        count += 1;
        rest = &rest[start + needle.len()..];
    }
    count
}

fn file_history_hunks(patch: &git2::Patch<'_>) -> Result<Vec<FileHistoryHunk>, GitRepositoryError> {
    (0..patch.num_hunks())
        .map(|index| {
            let (hunk, _) = patch
                .hunk(index)
                .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
            let start = |line: u32, count: u32| -> Result<usize, GitRepositoryError> {
                let start = if count == 0 {
                    line
                } else {
                    line.checked_sub(1)
                        .ok_or_else(|| file_history_error("invalid native hunk coordinate"))?
                };
                usize::try_from(start)
                    .map_err(|_| file_history_error("native hunk coordinate is not representable"))
            };
            let old = start(hunk.old_start(), hunk.old_lines())?;
            let new = start(hunk.new_start(), hunk.new_lines())?;
            Ok(FileHistoryHunk {
                old: old..old + hunk.old_lines() as usize,
                new: new..new + hunk.new_lines() as usize,
            })
        })
        .collect()
}

fn map_file_history_range(
    range: &std::ops::Range<usize>,
    hunks: &[FileHistoryHunk],
) -> Result<std::ops::Range<usize>, GitRepositoryError> {
    let endpoint = |point: usize, start: bool| -> Result<usize, GitRepositoryError> {
        let mut offset = 0_i128;
        for hunk in hunks {
            if point < hunk.new.start || (point == hunk.new.start && !hunk.new.is_empty()) {
                break;
            }
            if hunk.new.is_empty() && point == hunk.new.start {
                // A deletion at a boundary is outside the selected lines.
                return Ok(if start { hunk.old.end } else { hunk.old.start });
            }
            if point <= hunk.new.end {
                return Ok(if point == hunk.new.end {
                    hunk.old.end
                } else if start {
                    hunk.old.start
                } else {
                    hunk.old.end
                });
            }
            offset += hunk.old.len() as i128 - hunk.new.len() as i128;
        }
        usize::try_from(point as i128 + offset)
            .map_err(|_| file_history_error("mapped line coordinate is not representable"))
    };
    Ok(endpoint(range.start, true)?..endpoint(range.end, false)?)
}

fn render_file_history_range(
    full: &mut git2::Patch<'_>,
    old: &[u8],
    new: &[u8],
    old_range: &std::ops::Range<usize>,
    new_range: &std::ops::Range<usize>,
) -> Result<(String, String), GitRepositoryError> {
    let old_lines = old
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let new_lines = new
        .split_inclusive(|byte| *byte == b'\n')
        .collect::<Vec<_>>();
    let old_selected = old_lines
        .get(old_range.clone())
        .ok_or_else(|| file_history_error("ancestor range exceeds file contents"))?
        .concat();
    let new_selected = new_lines
        .get(new_range.clone())
        .ok_or_else(|| file_history_error("selected range exceeds file contents"))?
        .concat();
    let mut options = DiffOptions::new();
    // All selected context is contractual. Derive context from the input,
    // rather than relying on a fixed unified-diff context size.
    let context = u32::try_from(old_range.len().max(new_range.len()))
        .map_err(|_| file_history_error("selected context exceeds native patch representation"))?;
    options.context_lines(context).force_text(true);
    let mut patch =
        git2::Patch::from_buffers(&old_selected, None, &new_selected, None, Some(&mut options))
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    if patch.num_hunks() != 1 {
        return Err(file_history_error(
            "selected patch must contain one contextual hunk",
        ));
    }
    let buffer = patch
        .to_buf()
        .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    let text = String::from_utf8_lossy(&buffer);
    let body_start = text
        .find("\n@@")
        .and_then(|index| text[index + 1..].find('\n').map(|end| index + 2 + end))
        .ok_or_else(|| file_history_error("selected native patch has no hunk"))?;
    let coordinate = |range: &std::ops::Range<usize>| {
        if range.is_empty() {
            range.start
        } else {
            range.start + 1
        }
    };
    let body = format!(
        "@@ -{},{} +{},{} @@\n{}",
        coordinate(old_range),
        old_range.len(),
        coordinate(new_range),
        new_range.len(),
        &text[body_start..]
    )
    .replace("\r\n", "\n");
    let mut header = Vec::new();
    full.print(&mut |_, _, line| {
        if line.origin() == 'F' {
            header.extend_from_slice(line.content());
        }
        true
    })
    .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
    // Line-log headers retain file identity, not whole-file rename scoring.
    let header = String::from_utf8_lossy(&header)
        .split_inclusive('\n')
        .filter(|line| {
            ![
                "similarity index ",
                "dissimilarity index ",
                "rename from ",
                "rename to ",
                "copy from ",
                "copy to ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
        })
        .collect::<String>()
        .replace("\r\n", "\n");
    Ok((header, body))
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

fn commit_signature_header(signature: &GitSignature) -> Result<String, GitRepositoryError> {
    // Git permits <>. libgit2's signature constructor does not, so this path
    // writes the native commit object without inventing an email address.
    let (name, email) = if signature.email.is_empty() {
        let name = signature.name.trim_matches(|character| {
            character <= ' ' || matches!(character, ',' | ':' | ';' | '"' | '\\' | '\'')
        });
        if name.is_empty() || signature.name.contains(['<', '>', '\0', '\n', '\r']) {
            return Err(GitRepositoryError::Reference(error_details(
                git2::Error::from_str("commit signature has an invalid name"),
            )));
        }
        (name.to_owned(), String::new())
    } else {
        let validated = commit_signature(signature)?;
        let name = validated
            .name()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        let email = validated
            .email()
            .map_err(|error| GitRepositoryError::Reference(error_details(error)))?;
        if name.contains(['\n', '\r']) || email.contains(['\n', '\r']) {
            return Err(GitRepositoryError::Reference(error_details(
                git2::Error::from_str("commit signature contains a line break"),
            )));
        }
        (name.to_owned(), email.to_owned())
    };
    let offset = signature.offset_minutes.unsigned_abs();
    Ok(format!(
        "{name} <{email}> {} {}{:02}{:02}\n",
        signature.timestamp_seconds,
        if signature.offset_minutes < 0 {
            '-'
        } else {
            '+'
        },
        offset / 60,
        offset % 60,
    ))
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

fn convert_checkout_eol(
    bytes: &mut Vec<u8>,
    eol: gix_filter::eol::AttributesDigest,
    config: gix_filter::eol::Configuration,
) -> Result<(), GitRepositoryError> {
    let mut converted = Vec::new();
    if gix_filter::eol::convert_to_worktree(bytes, eol, &mut converted, config).map_err(
        |error| {
            GitRepositoryError::Head(GitErrorDetails {
                code: "CheckoutConversion".to_owned(),
                message: error.to_string(),
            })
        },
    )? {
        *bytes = converted;
    }
    Ok(())
}

pub(crate) fn automatic_checkout_preserves_bytes(bytes: &[u8]) -> bool {
    automatic_checkout_preserves(bytes)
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

    #[test]
    fn repository_owner_rejection_explains_scoped_trust_recovery() {
        // Recorded native error: POR root-cause-soda-repository-owner-discovery.
        let error = GitRepositoryError::Discover(super::GitErrorDetails {
            code: "Owner".to_owned(),
            message: "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
                .to_owned(),
        });
        let diagnostic = error.to_string();
        let recovery = "If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration";

        assert!(
            diagnostic.contains(recovery),
            "owner rejection must explain explicit, repository-scoped trust recovery: {diagnostic}"
        );
    }

    #[test]
    fn repository_owner_rejection_requires_the_repository_root_for_metadata_paths() {
        let error = GitRepositoryError::Discover(super::GitErrorDetails {
            code: "Owner".to_owned(),
            message: "repository path 'C:/shared/metadata' is not owned by current user".to_owned(),
        });
        let recovery = "Verify the repository owner. If you trust this repository, add 'C:/shared/metadata' to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

        assert_eq!(error.recovery_hint().as_deref(), Some(recovery));
    }

    #[test]
    fn repository_owner_rejection_requests_the_repository_root_when_native_path_is_unknown() {
        let error = GitRepositoryError::Discover(super::GitErrorDetails {
            code: "Owner".to_owned(),
            message: "repository ownership could not be verified".to_owned(),
        });
        let recovery = "Verify the repository owner. If you trust this repository, add its exact repository path to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

        assert_eq!(error.recovery_hint().as_deref(), Some(recovery));
    }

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

    #[test]
    fn materialization_preserves_selected_policy_before_later_missing_baseline_tree() {
        let (owned, repository) = committed_test_repository("materialization-drain-error-order");
        repository
            .config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        commit_file(&repository, "a.txt", "old\n");
        fs::create_dir(owned.path().join("z")).required("baseline directory");
        commit_file(&repository, "z/old.txt", "old child\n");
        commit_file(
            &repository,
            ".gitattributes",
            "a.txt working-tree-encoding=qualification-invalid\n",
        );
        let head = repository
            .head()
            .required("HEAD")
            .peel_to_commit()
            .required("commit");
        let tree = head.tree().required("HEAD tree");
        let missing = tree.get_name("z").required("baseline subtree").id();
        let mut nested = repository.treebuilder(None).required("new subtree");
        nested
            .insert(
                "new.txt",
                repository.blob(b"new child\n").required("new child"),
                0o100644,
            )
            .required("new child entry");
        let mut builder = repository
            .treebuilder(Some(&tree))
            .required("target builder");
        builder
            .insert("z", nested.write().required("new subtree tree"), 0o040000)
            .required("new subtree entry");
        builder
            .insert(
                "a.txt",
                repository.blob(b"new\n").required("new blob"),
                0o100644,
            )
            .required("selected target entry");
        let target_tree = repository
            .find_tree(builder.write().required("target tree"))
            .required("find target tree");
        let signature =
            Signature::now("Marcus Markiewicz", "audit@example.invalid").required("signature");
        let target_commit = repository
            .commit(
                None,
                &signature,
                &signature,
                "target",
                &target_tree,
                &[&head],
            )
            .required("target commit");
        fs::write(owned.path().join("protected.keep"), b"untracked\n")
            .required("protected untracked file");
        // A later unavailable baseline tree must not hide an earlier selected
        // policy error. A full-target native diff traverses it before notifying.
        let missing_hex = missing.to_string();
        fs::remove_file(
            repository
                .path()
                .join("objects")
                .join(&missing_hex[..2])
                .join(&missing_hex[2..]),
        )
        .required("simulate unavailable later baseline subtree");
        let selector = Repository::open(owned.path()).required("fresh selector");
        let original = selector.index().required("attached original index");
        let original_path = original.path().required("disk index path").to_path_buf();
        let fields = || {
            Repository::open(owned.path())
                .required("canonical repository")
                .index()
                .required("canonical index")
                .iter()
                .map(|entry| format!("{entry:?}"))
                .collect::<Vec<_>>()
        };
        let original_fields = fields();
        let index_bytes = fs::read(repository.path().join("index")).required("index bytes");
        let head_bytes = fs::read(repository.path().join("HEAD")).required("HEAD bytes");
        let references = || {
            let mut references: Vec<_> = repository
                .references()
                .required("references")
                .map(|reference| {
                    let reference = reference.required("reference");
                    (
                        reference.name().required("reference name").to_owned(),
                        reference.target(),
                        reference
                            .symbolic_target()
                            .required("symbolic target")
                            .map(str::to_owned),
                    )
                })
                .collect();
            references.sort();
            references
        };
        let references_before = references();
        let objects = || {
            let mut ids = std::collections::BTreeSet::new();
            repository
                .odb()
                .required("ODB")
                .foreach(|id| {
                    ids.insert(*id);
                    true
                })
                .required("ODB enumeration");
            ids
        };
        let objects_before = objects();
        let paths = [".gitattributes", "a.txt", "z/old.txt", "protected.keep"];
        let worktree = || {
            paths.map(|path| fs::read(owned.path().join(path)).required("protected worktree bytes"))
        };
        let worktree_before = worktree();
        let assert_state = || {
            assert_eq!(fields(), original_fields);
            assert_eq!(
                original
                    .iter()
                    .map(|entry| format!("{entry:?}"))
                    .collect::<Vec<_>>(),
                original_fields
            );
            assert_eq!(original.path(), Some(original_path.as_path()));
            assert_eq!(
                fs::read(repository.path().join("index")).required("index after"),
                index_bytes
            );
            assert_eq!(
                fs::read(repository.path().join("HEAD")).required("HEAD after"),
                head_bytes
            );
            assert_eq!(references(), references_before);
            assert_eq!(objects(), objects_before);
            assert_eq!(worktree(), worktree_before);
        };
        let sdk = GitRepository::discover(owned.path()).required("SDK");
        let baseline = sdk
            .reset_hard(target_commit)
            .required_err("accepted materializer must report the earlier selected policy");
        assert!(matches!(
            baseline,
            GitRepositoryError::CheckoutForm(CheckoutFormError::UnsupportedAttribute {
                ref attribute,
                ref value
            }) if attribute == "working-tree-encoding" && value == "qualification-invalid"
        ));
        assert_state();
        let mut target = git2::Index::new().required("fixed full target");
        target.read_tree(&target_tree).required("read target tree");
        let target_fields: Vec<_> = target.iter().map(|entry| format!("{entry:?}")).collect();
        let mut notification = None;
        let mut options = CheckoutBuilder::new();
        options
            .force()
            .disable_filters(true)
            .update_index(false)
            .refresh(false)
            .disable_pathspec_match(true);
        for entry in target.iter() {
            options.path(super::materialization_path(&entry).required("literal target leaf"));
        }
        options
            .notify_on(git2::CheckoutNotificationType::UPDATED)
            .notify(|_, path, _, _, _| {
                notification = Some(path.map(Path::to_path_buf));
                false
            });
        let native_error = selector
            .checkout_index(Some(&mut target), Some(&mut options))
            .required_err("full-target native diff requires the later baseline subtree");
        drop(options);
        assert_eq!(
            (native_error.code(), notification),
            (git2::ErrorCode::NotFound, None)
        );
        assert_eq!(
            native_error.message(),
            format!("object not found - no match for id ({missing})")
        );
        assert_eq!(
            target
                .iter()
                .map(|entry| format!("{entry:?}"))
                .collect::<Vec<_>>(),
            target_fields
        );
        assert_state();
    }

    #[test]
    fn materialization_native_selector_cancels_before_df_and_content_writes() {
        let (owned, repository) = committed_test_repository("materialization-selector");
        repository
            .config()
            .required("read config")
            .set_bool("core.autocrlf", false)
            .required("disable CRLF");
        commit_file(&repository, "tracked.txt", "old\n");
        commit_file(&repository, "same.txt", "same\n");
        commit_file(&repository, "dir", "blocker\n");
        let head = repository
            .head()
            .required("read head")
            .peel_to_commit()
            .required("read commit");
        let tree = head.tree().required("read tree");
        let mut target = repository.treebuilder(Some(&tree)).required("build target");
        target
            .insert(
                "tracked.txt",
                repository.blob(b"new\n").required("write blob"),
                0o100644,
            )
            .required("insert target");
        let mut nested = repository.treebuilder(None).required("build nested target");
        nested
            .insert(
                "leaf.txt",
                repository.blob(b"leaf\n").required("write leaf"),
                0o100644,
            )
            .required("insert leaf");
        target
            .insert(
                "dir",
                nested.write().required("write nested tree"),
                0o040000,
            )
            .required("insert directory");
        let tree = repository
            .find_tree(target.write().required("write target tree"))
            .required("find target");
        let native = Repository::open(owned.path()).required("open independent selector");
        let mut index = git2::Index::new().required("create target scratch");
        index.read_tree(&tree).required("read target scratch");
        let original = fs::read(repository.path().join("index")).required("read original index");
        let target_fields: Vec<_> = index.iter().map(|entry| format!("{entry:?}")).collect();
        assert_eq!(
            super::materialization_batch_selection(&native, &mut index, Path::new(""))
                .required("state-safe full batch"),
            ["dir/leaf.txt", "tracked.txt"]
                .map(PathBuf::from)
                .into_iter()
                .collect()
        );
        assert_eq!(
            super::materialization_batch_selection(&native, &mut index, Path::new("dir"))
                .required("state-safe source scope"),
            [PathBuf::from("dir/leaf.txt")].into_iter().collect()
        );
        assert_eq!(
            super::materialization_batch_selection(&native, &mut index, Path::new("absent"))
                .required("empty target scope"),
            std::collections::BTreeSet::new()
        );
        assert_eq!(
            index
                .iter()
                .map(|entry| format!("{entry:?}"))
                .collect::<Vec<_>>(),
            target_fields
        );
        for (path, expected) in [
            ("tracked.txt", super::CheckoutSelection::Selected),
            ("same.txt", super::CheckoutSelection::NotSelected),
            ("dir/leaf.txt", super::CheckoutSelection::Selected),
        ] {
            assert_eq!(
                super::materialization_selection(&native, &mut index, Path::new(path))
                    .required("native selection"),
                expected
            );
            let mut scoped = git2::Index::new().required("scoped target");
            scoped
                .add(&index.get_path(Path::new(path), 0).required("target entry"))
                .required("scoped entry");
            assert_eq!(
                super::materialization_selection(&native, &mut scoped, Path::new(path))
                    .required("scoped native selection"),
                expected
            );
        }
        assert_eq!(
            fs::read(owned.path().join("tracked.txt")).required("read selected"),
            b"old\n"
        );
        assert_eq!(
            fs::read(owned.path().join("dir")).required("read blocker"),
            b"blocker\n"
        );
        assert_eq!(
            fs::read(repository.path().join("index")).required("read index"),
            original
        );
        super::materialization_prepare(&native, &index, owned.path(), Path::new("dir"))
            .required("native blocker preparation");
        native
            .checkout_index(
                Some(&mut index),
                Some(&mut super::materialization_options(Path::new(
                    "dir/leaf.txt",
                ))),
            )
            .required("native leaf writer");
        assert_eq!(
            fs::read(owned.path().join("dir/leaf.txt")).required("read leaf"),
            b"leaf\n"
        );
        assert_eq!(
            fs::read(repository.path().join("index")).required("read unchanged index"),
            original
        );
    }

    #[test]
    fn materialization_scoped_removal_and_reused_memory_match_native() {
        for empty in [false, true] {
            let (owned, repository) = committed_test_repository("materialization-scoped-roles");
            fs::create_dir(owned.path().join("dir")).required("directory");
            commit_file(&repository, "dir/selected.txt", "old\n");
            commit_file(&repository, "dir/keep.txt", "keep\n");
            let original_bytes = fs::read(repository.path().join("index")).required("disk index");
            let mut target = repository.index().required("target");
            let path = Path::new("dir/selected.txt");
            let canonical = target.get_path(path, 0).required("selected entry");
            let preparation = Repository::open(owned.path()).required("preparation role");
            if empty {
                let tree = preparation
                    .find_tree(
                        preparation
                            .treebuilder(None)
                            .required("empty builder")
                            .write()
                            .required("empty tree"),
                    )
                    .required("empty tree");
                preparation
                    .checkout_tree(
                        tree.as_object(),
                        Some(super::materialization_options(path).remove_untracked(true)),
                    )
                    .required("scoped empty removal");
            } else {
                super::materialization_prepare(&preparation, &target, owned.path(), path)
                    .required("full target removal");
            }
            let writer = Repository::open(owned.path()).required("writer role");
            let mut original =
                super::materialization_scratch(&target, None).required("memory original");
            writer.set_index(&mut original).required("install original");
            let odb = writer.odb().required("writer odb");
            let memory = odb.add_new_mempack_backend(3).required("writer memory");
            for bytes in [
                b"one\n".as_slice(),
                b"two different\n".as_slice(),
                b"three\n".as_slice(),
            ] {
                {
                    let mut entry = target.get_path(path, 0).required("canonical entry");
                    entry.id = odb
                        .write(git2::ObjectType::Blob, bytes)
                        .required("temporary blob");
                    let mut scoped = git2::Index::new().required("scoped writer");
                    scoped.add(&entry).required("temporary entry");
                    writer
                        .checkout_index(
                            Some(&mut scoped),
                            Some(&mut super::materialization_options(path)),
                        )
                        .required("native writer");
                }
                memory.reset().required("release completed buffer");
                let mut pack = git2::Buf::new();
                memory
                    .dump(&writer, &mut pack)
                    .required("empty memory pack");
                assert_eq!(&pack[..12], b"PACK\0\0\0\x02\0\0\0\0");
                assert_eq!(
                    fs::read(owned.path().join(path)).required("selected bytes"),
                    bytes
                );
                assert_eq!(
                    fs::read(owned.path().join("dir").join("keep.txt")).required("sibling bytes"),
                    b"keep\n"
                );
                assert_eq!(
                    writer
                        .index()
                        .required("writer index")
                        .get_path(path, 0)
                        .required("original entry")
                        .id,
                    canonical.id
                );
                assert_eq!(
                    fs::read(repository.path().join("index")).required("unchanged disk index"),
                    original_bytes
                );
            }
            target.add(&canonical).required("canonical target");
        }
    }

    #[test]
    fn materialization_target_index_source_and_canonical_native_metadata() {
        let (owned, repository) = committed_test_repository("materialization-target-source");
        let mut config = repository.config().required("read config");
        config
            .set_bool("core.autocrlf", false)
            .required("disable CRLF");
        config
            .set_bool("core.filemode", false)
            .required("disable executable-bit probing");
        commit_file(
            &repository,
            ".gitattributes",
            "tracked.txt working-tree-encoding=UTF-16BE\n",
        );
        commit_file(&repository, "tracked.txt", "old\n");
        let start = repository
            .head()
            .required("read head")
            .target()
            .required("head target");
        let parent = repository.find_commit(start).required("find parent");
        let mut target = repository
            .treebuilder(Some(&parent.tree().required("find parent tree")))
            .required("build target");
        target
            .insert(
                ".gitattributes",
                repository
                    .blob(b"tracked.txt text eol=lf working-tree-encoding=UTF-16LE filter=owned\n")
                    .required("write target attributes"),
                0o100644,
            )
            .required("insert target attributes");
        let canonical = repository.blob(b"new\n").required("write canonical blob");
        target
            .insert("tracked.txt", canonical, 0o100755)
            .required("insert executable target");
        let tree = repository
            .find_tree(target.write().required("write target tree"))
            .required("read target tree");
        let signature =
            Signature::now("Marcus Markiewicz", "audit@example.invalid").required("signature");
        let target = repository
            .commit(None, &signature, &signature, "target", &tree, &[&parent])
            .required("commit target");
        let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
        config
            .set_str("filter.owned.smudge", &format!("{prefix} fail"))
            .required("configure owned driver");
        config
            .set_bool("filter.owned.required", true)
            .required("require driver");
        let sdk = GitRepository::discover(owned.path()).required("discover SDK");
        let cached = sdk._repository.index().required("prime caller index");
        let before = cached
            .get_path(Path::new("tracked.txt"), 0)
            .required("cached entry")
            .id;
        let raw = fs::read(repository.path().join("index")).required("read raw index");
        let error = sdk
            .materialize_checkout(target, Path::new("tracked.txt"), Some(target))
            .required_err("real target-source smudge must fail");
        assert!(matches!(
            error,
            GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed { .. })
        ));
        assert_eq!(
            cached
                .get_path(Path::new("tracked.txt"), 0)
                .required("unchanged cache")
                .id,
            before
        );
        assert_eq!(
            fs::read(repository.path().join("index")).required("read preserved index"),
            raw
        );
        config
            .set_str("filter.owned.smudge", &format!("{prefix} smudge"))
            .required("configure successful retry");
        sdk.materialize_checkout(target, Path::new("tracked.txt"), Some(target))
            .required("materialize target-source seam");
        let bytes = fs::read(owned.path().join("tracked.txt")).required("read output");
        assert_eq!(bytes, b"WORK:n\0e\0w\0\n\0");
        assert_eq!(
            cached
                .get_path(Path::new("tracked.txt"), 0)
                .required("published cached entry")
                .id,
            canonical
        );
        let fresh = Repository::open(owned.path()).required("open fresh reader");
        let metadata = fresh
            .index()
            .required("read published index")
            .get_path(Path::new("tracked.txt"), 0)
            .required("read published entry");
        assert_eq!(metadata.id, canonical);
        assert_eq!(metadata.mode, 0o100755);
        assert_eq!(metadata.file_size as usize, bytes.len());
        assert!(metadata.mtime.seconds() > 0);
        assert_eq!(
            fresh.head().required("read retained head").target(),
            Some(start)
        );
        assert_eq!(
            fs::read(owned.path().join(".gitattributes")).required("read current attributes"),
            b"tracked.txt working-tree-encoding=UTF-16BE\n"
        );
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
    fn checkout_policy_preserves_builtin_rules_with_optional_named_filters() {
        let (test_repository, repository) = committed_test_repository("checkout-policy-filters");
        commit_file(
            &repository,
            ".gitattributes",
            "named.txt filter=lfs\ntrue.txt filter=true\ndiff.txt diff=custom\nencoded.txt working-tree-encoding=UTF-16\n",
        );
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        let named = discovered
            .checkout_form_policy(Path::new("named.txt"))
            .required("optional named filter keeps builtin policy");

        let true_filter = discovered
            .checkout_form_policy(Path::new("true.txt"))
            .required("optional true-named filter keeps builtin policy");

        let plain = discovered
            .checkout_form_policy(Path::new("plain.txt"))
            .required("plain checkout policy");
        assert_eq!(named, plain);
        assert_eq!(true_filter, plain);
        assert_eq!(
            discovered
                .checkout_form_policy(Path::new("diff.txt"))
                .required("diff driver must not change checkout bytes"),
            plain
        );

        let encoded_blob = repository.blob(b"encoded\n").required("encoded blob");
        assert_eq!(
            discovered
                .read_blob_worktree_form(encoded_blob, Path::new("encoded.txt"))
                .required("supported UTF-16 checkout conversion"),
            vec![
                0xfe, 0xff, 0x00, b'e', 0x00, b'n', 0x00, b'c', 0x00, b'o', 0x00, b'd', 0x00, b'e',
                0x00, b'd', 0x00, b'\n'
            ]
        );
        assert_eq!(
            discovered
                .read_blob_index_worktree_form(encoded_blob, Path::new("encoded.txt"))
                .required("supported INDEX_ONLY UTF-16 checkout conversion"),
            vec![
                0xfe, 0xff, 0x00, b'e', 0x00, b'n', 0x00, b'c', 0x00, b'o', 0x00, b'd', 0x00, b'e',
                0x00, b'd', 0x00, b'\n'
            ]
        );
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
        repository
            .remote(
                "bravo",
                "ssh://user%5Cdomain@example.invalid:2222/bravo.git",
            )
            .required("create SSH remote");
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
                    name: "bravo".to_owned(),
                    fetch_url: "ssh://user%5Cdomain@example.invalid:2222/bravo.git".to_owned(),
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
                // Git executes credential helpers through `sh -c` when `sh` is on PATH,
                // so Windows backslashes would be stripped as shell escapes.
                &format!(
                    "store --file={}",
                    credentials_path.to_string_lossy().replace('\\', "/")
                ),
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
    fn byte_checkout_matches_native_forms_without_changing_stored_bytes() {
        for (attributes, canonical, expected) in [
            (
                "text=auto eol=lf",
                "base\0\r\nbinary\n",
                "base\0\r\nbinary\n",
            ),
            (
                "text=auto eol=crlf",
                "base\0\r\nbinary\n",
                "base\0\r\nbinary\n",
            ),
            ("-text eol=lf", "base\r\nmixed\n", "base\r\nmixed\n"),
            ("-text eol=crlf", "base\r\nmixed\n", "base\r\nmixed\n"),
            ("text eol=crlf", "base\0\n", "base\0\r\n"),
            ("text eol=lf", "stored\r\nmixed\n", "stored\r\nmixed\n"),
            ("text eol=crlf", "stored\n", "stored\r\n"),
            (
                "text=auto eol=crlf",
                "stored\r\nmixed\n",
                "stored\r\nmixed\n",
            ),
        ] {
            let (owned, repository) = committed_test_repository("byte-checkout-native");
            repository
                .config()
                .required("config")
                .set_bool("core.autocrlf", false)
                .required("disable autocrlf");
            commit_file(&repository, "tracked.txt", canonical);
            commit_file(
                &repository,
                ".gitattributes",
                &format!("tracked.txt {attributes}\n"),
            );
            let oid = repository
                .head()
                .required("head")
                .peel_to_tree()
                .required("tree")
                .get_path(Path::new("tracked.txt"))
                .required("entry")
                .id();
            fs::remove_file(owned.path().join("tracked.txt"))
                .required("require native materialization");
            repository
                .checkout_head(Some(CheckoutBuilder::new().force().path("tracked.txt")))
                .required("native checkout");
            assert_eq!(
                fs::read(owned.path().join("tracked.txt")).required("native bytes"),
                expected.as_bytes(),
                "{attributes}"
            );
            let index_before = fs::read(repository.path().join("index")).required("index snapshot");
            let reader = GitRepository::discover(owned.path()).required("reader");
            assert_eq!(
                reader
                    .read_blob_worktree_form(oid, "tracked.txt")
                    .required("blob checkout"),
                expected.as_bytes(),
                "{attributes}"
            );
            assert_eq!(
                reader
                    .read_head_worktree_form("tracked.txt")
                    .required("head checkout"),
                Some(expected.as_bytes().to_vec()),
                "{attributes}"
            );
            assert_eq!(
                reader
                    .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                    .required("index checkout"),
                expected.as_bytes(),
                "{attributes}"
            );
            assert_eq!(
                reader.read_blob(oid).required("canonical bytes"),
                canonical.as_bytes()
            );
            assert_eq!(
                fs::read(repository.path().join("index")).required("preserved index"),
                index_before
            );
            assert_eq!(
                fs::read(owned.path().join("tracked.txt")).required("preserved worktree"),
                expected.as_bytes()
            );
        }
    }

    #[test]
    fn byte_checkout_preserves_attribute_sources_and_local_config_scope() {
        let (owned, repository) = committed_test_repository("byte-checkout-sources");
        repository
            .config()
            .required("config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        commit_file(&repository, "tracked.txt", "canonical\n");
        commit_file(&repository, ".gitattributes", "tracked.txt text eol=lf\n");
        let head = repository
            .head()
            .required("head")
            .target()
            .required("head oid");
        let oid = repository
            .head()
            .required("head")
            .peel_to_tree()
            .required("tree")
            .get_path(Path::new("tracked.txt"))
            .required("entry")
            .id();
        fs::write(
            owned.path().join(".gitattributes"),
            "tracked.txt text eol=crlf\n",
        )
        .required("pending attributes");
        let reader = GitRepository::discover(owned.path()).required("reader");
        let frozen = reader
            .checkout_form_reader_at(head)
            .required("frozen reader");
        assert_eq!(
            reader
                .read_blob_worktree_form(oid, "tracked.txt")
                .required("worktree attributes"),
            b"canonical\r\n"
        );
        assert_eq!(
            frozen
                .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                .required("frozen attributes"),
            b"canonical\n"
        );
        fs::remove_file(owned.path().join(".gitattributes")).required("remove worktree attributes");
        let reader = GitRepository::discover(owned.path()).required("fresh fallback reader");
        assert_eq!(
            reader
                .read_blob_worktree_form(oid, "tracked.txt")
                .required("index fallback"),
            b"canonical\n"
        );
        fs::write(
            repository.path().join("info").join("attributes"),
            "tracked.txt -text eol=crlf\n",
        )
        .required("info attributes");
        let reader = GitRepository::discover(owned.path()).required("fresh reader");
        assert_eq!(
            reader
                .read_blob_worktree_form(oid, "tracked.txt")
                .required("info override"),
            b"canonical\n"
        );
        assert_eq!(
            reader
                .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                .required("index info override"),
            b"canonical\n"
        );
        assert_eq!(
            reader
                .local_config_value("core.autocrlf")
                .required("local config"),
            Some("false".to_owned())
        );
        let override_path = owned.path().join("effective.config");
        fs::write(&override_path, "[core]\n\tautocrlf = true\n").required("effective override");
        let mut effective = git2::Config::new().required("effective config");
        effective
            .add_file(
                &repository.path().join("config"),
                git2::ConfigLevel::Local,
                false,
            )
            .required("local level");
        effective
            .add_file(&override_path, git2::ConfigLevel::App, false)
            .required("application level");
        reader
            ._repository
            .set_config(&effective)
            .required("effective SDK config");
        assert_eq!(
            reader
                .config_value("core.autocrlf")
                .required("effective value"),
            Some("true".to_owned())
        );
        assert_eq!(
            reader
                .worktree_form_from_bytes("other.txt", b"canonical\n")
                .required("reader local policy"),
            b"canonical\n"
        );
        assert_eq!(
            reader
                .checkout_conversion(Path::new("other.txt"), git2::AttrCheckFlags::default())
                .required("SDK effective policy")
                .apply(owned.path(), Path::new("other.txt"), oid, b"canonical\n")
                .required("SDK conversion"),
            b"canonical\r\n"
        );
    }

    #[test]
    fn byte_checkout_encodes_after_eol_and_smudges_once_with_strict_errors() {
        for label in ["UTF-16LE", "UTF-16BE", "UTF-16"] {
            let (owned, repository) = committed_test_repository("byte-checkout-encoding");
            repository
                .config()
                .required("config")
                .set_bool("core.autocrlf", false)
                .required("disable autocrlf");
            commit_file(&repository, "tracked.txt", "stored\r\n");
            commit_file(
                &repository,
                ".gitattributes",
                &format!("tracked.txt text eol=lf working-tree-encoding={label} filter=owned\n"),
            );
            let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
            repository
                .config()
                .required("config")
                .set_str("filter.owned.smudge", &format!("{prefix} smudge"))
                .required("smudge driver");
            repository
                .config()
                .required("config")
                .set_bool("filter.owned.required", true)
                .required("required driver");
            let reader = GitRepository::discover(owned.path()).required("reader");
            let canonical = b"stored\r\n";
            let mut expected = if label == "UTF-16" {
                vec![0xfe, 0xff]
            } else {
                Vec::new()
            };
            for unit in "stored\r\n".encode_utf16() {
                expected.extend(if label == "UTF-16LE" {
                    unit.to_le_bytes()
                } else {
                    unit.to_be_bytes()
                });
            }
            let oid = repository.blob(canonical).required("canonical blob");
            assert_eq!(
                reader
                    .read_blob_index_worktree_form(oid, Path::new("tracked.txt"))
                    .required("filter-free index reader"),
                expected
            );
            let smudged = [b"WORK:".as_slice(), expected.as_slice()].concat();
            assert_eq!(
                reader
                    .read_blob_worktree_form(oid, "tracked.txt")
                    .required("encoded then smudged"),
                smudged
            );
            assert_eq!(
                reader
                    .read_head_worktree_form("tracked.txt")
                    .required("encoded head"),
                Some(smudged)
            );
            let index_before = fs::read(repository.path().join("index")).required("index snapshot");
            let work_before = fs::read(owned.path().join("tracked.txt")).required("work snapshot");
            let invalid = repository
                .blob(b"\xff")
                .required("malformed canonical blob");
            let head = repository
                .head()
                .required("head")
                .peel_to_commit()
                .required("commit");
            let tree = head.tree().required("head tree");
            let mut builder = repository
                .treebuilder(Some(&tree))
                .required("malformed tree");
            builder
                .insert("tracked.txt", invalid, 0o100644)
                .required("malformed entry");
            let tree = repository
                .find_tree(builder.write().required("write malformed tree"))
                .required("malformed tree object");
            let signature =
                Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
            let target = repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "malformed checkout",
                    &tree,
                    &[&head],
                )
                .required("malformed head");
            let reader = GitRepository::discover(owned.path()).required("malformed reader");
            for result in [
                reader.worktree_form_from_bytes("tracked.txt", b"\xff"),
                reader.read_blob_worktree_form(invalid, "tracked.txt"),
                reader.read_blob_index_worktree_form(invalid, Path::new("tracked.txt")),
                reader
                    .read_head_worktree_form("tracked.txt")
                    .map(|bytes| bytes.required("head bytes")),
            ] {
                assert!(matches!(
                    result.required_err("strict encoding failure"),
                    GitRepositoryError::CheckoutForm(
                        CheckoutFormError::MalformedWorkingTreeEncoding { .. }
                    )
                ));
            }
            assert_eq!(
                fs::read(repository.path().join("index")).required("preserved index"),
                index_before
            );
            assert_eq!(
                fs::read(owned.path().join("tracked.txt")).required("preserved worktree"),
                work_before
            );
            assert_eq!(
                repository.head().required("preserved head").target(),
                Some(target)
            );
        }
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
    fn head_worktree_form_preserves_bytes_for_unconfigured_optional_filters() {
        let (test_repository, repository) = committed_test_repository("head-worktree-form-filter");
        commit_file(&repository, "named.txt", "stored\n");
        commit_file(
            &repository,
            ".gitattributes",
            "named.txt filter=soda-test-optional\n",
        );
        let mut config = repository.config().required("open owned filter config");
        for operation in ["process", "clean", "smudge"] {
            config
                .set_str(&format!("filter.soda-test-optional.{operation}"), "")
                .required("override ambient filter command");
        }
        config
            .set_bool("filter.soda-test-optional.required", false)
            .required("set optional owned filter policy");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");

        assert_eq!(
            discovered
                .read_head_worktree_form(Path::new("named.txt"))
                .required("unconfigured optional HEAD filter preserves bytes"),
            Some(b"stored\n".to_vec())
        );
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
    fn list_worktrees_skips_missing_linked_worktree_checkout() {
        let (test_repository, repository) =
            committed_test_repository("list-worktrees-missing-checkout");
        commit_file(&repository, "tracked.txt", "tracked");
        let target = repository
            .head()
            .required("read list-worktrees-missing-checkout target HEAD")
            .target()
            .required("list-worktrees-missing-checkout target HEAD has a target");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let repository_name = test_repository
            .path()
            .file_name()
            .required("test repository has a directory name")
            .to_string_lossy();
        let worktree_live = test_repository
            .path()
            .with_file_name(format!("{}-worktree-live", repository_name));
        let worktree_stale = test_repository
            .path()
            .with_file_name(format!("{}-worktree-stale", repository_name));

        discovered
            .worktree_add_detached(&worktree_live, target)
            .required("create live detached linked worktree");
        discovered
            .worktree_add_detached(&worktree_stale, target)
            .required("create stale detached linked worktree");

        fs::remove_dir_all(&worktree_stale).required("delete stale linked worktree checkout");
        let stale_worktree_name = worktree_stale
            .file_name()
            .required("stale linked worktree has a directory name")
            .to_string_lossy();
        let stale_admin_directory = test_repository
            .path()
            .join(".git")
            .join("worktrees")
            .join(stale_worktree_name.as_ref());
        assert!(stale_admin_directory.exists());

        let listed: Vec<GitWorktreeInfo> = discovered
            .list_worktrees()
            .required("list_worktrees must skip missing linked worktree");
        assert_eq!(listed.len(), 2);
        let main_path = repository
            .workdir()
            .required("list-worktrees-missing-checkout repository has a worktree")
            .to_path_buf();
        assert!(listed
            .iter()
            .any(|entry| crate::interlock::paths_equal(&entry.path, &main_path)));
        assert!(listed
            .iter()
            .any(|entry| crate::interlock::paths_equal(&entry.path, &worktree_live)));
        assert!(stale_admin_directory.exists());

        fs::remove_dir_all(&worktree_live)
            .required("remove live linked worktree after missing checkout test");
        drop(discovered);
        drop(repository);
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
    fn worktree_remove_force_propagates_non_missing_input_resolution_error() {
        let (test_repository, _repository) =
            committed_test_repository("worktree-remove-force-invalid-input");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let invalid_path = Path::new("invalid\0worktree");

        let error = discovered
            .worktree_remove_force(invalid_path)
            .required_err("reject invalid worktree path");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details)
                if !details.code.eq_ignore_ascii_case("notfound")
                    && details.code.starts_with("Io(")
        ));
    }

    #[test]
    fn unknown_missing_path_preserves_missing_registered_worktree() {
        let (test_repository, repository) =
            committed_test_repository("worktree-remove-force-missing-unknown");
        let linked_path = test_repository.path().with_file_name(format!(
            "{}-missing",
            test_repository
                .path()
                .file_name()
                .required("test repository has a directory name")
                .to_string_lossy()
        ));
        let worktree = repository
            .worktree("remove-force-missing", &linked_path, None)
            .required("create missing registered worktree");
        drop(worktree);
        fs::remove_dir_all(&linked_path).required("remove registered worktree directory");

        let unknown_path = linked_path.with_file_name(format!(
            "{}-unknown",
            linked_path
                .file_name()
                .required("missing worktree has a directory name")
                .to_string_lossy()
        ));
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let error = discovered
            .worktree_remove_force(&unknown_path)
            .required_err("reject unknown missing worktree path");

        assert!(matches!(
            error,
            GitRepositoryError::Reference(details)
                if details.code == "NotFound"
                    && details.message.contains("worktree not found")
        ));
        assert!(repository.find_worktree("remove-force-missing").is_ok());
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
    fn commit_object_preserves_empty_email_metadata() {
        let (fixture, repository) = committed_test_repository("commit-object-empty-email");
        let parent = repository
            .head()
            .required("HEAD")
            .peel_to_commit()
            .required("parent");
        let tree = parent.tree_id();
        let second_parent = repository
            .commit(
                None,
                &parent.author(),
                &parent.committer(),
                "second parent",
                &parent.tree().required("parent tree"),
                &[&parent],
            )
            .required("second parent object");
        let before = repository_snapshot(&repository);
        let discovered = GitRepository::discover(fixture.path()).required("discover");
        for (author_email, committer_email) in [
            ("", "committer@example.invalid"),
            ("author@example.invalid", ""),
            ("", ""),
        ] {
            let author = GitSignature {
                name: "Empty Email Author".to_owned(),
                email: author_email.to_owned(),
                timestamp_seconds: 1_701_234_567,
                offset_minutes: 330,
            };
            let committer = GitSignature {
                name: "Empty Email Committer".to_owned(),
                email: committer_email.to_owned(),
                timestamp_seconds: 1_701_234_890,
                offset_minutes: -30,
            };
            for parents in [vec![], vec![parent.id(), second_parent]] {
                let oid = discovered
                    .commit_object(tree, &parents, "empty email metadata", &author, &committer)
                    .required("G9_EMPTY_EMAIL_COMMIT_OBJECT");
                let commit = repository
                    .find_commit(oid)
                    .required("read empty-email commit");
                assert_eq!(commit.tree_id(), tree);
                assert_eq!(commit.parent_ids().collect::<Vec<_>>(), parents);
                assert_eq!(commit.message().required("message"), "empty email metadata");
                for (actual, expected) in
                    [(commit.author(), &author), (commit.committer(), &committer)]
                {
                    assert_eq!(actual.name().required("identity name"), expected.name);
                    assert_eq!(actual.email().required("identity email"), expected.email);
                    assert_eq!(actual.when().seconds(), expected.timestamp_seconds);
                    assert_eq!(actual.when().offset_minutes(), expected.offset_minutes);
                }
                assert_eq!(repository_snapshot(&repository), before);
            }
        }
        drop(parent);
        drop(repository);
    }

    #[test]
    fn commit_object_empty_email_retains_validation_and_commit_policy() {
        let (fixture, repository) = committed_test_repository("commit-object-empty-email-policy");
        let parent = repository
            .head()
            .required("HEAD")
            .peel_to_commit()
            .required("parent");
        let discovered = GitRepository::discover(fixture.path()).required("discover");
        let mut signature = GitSignature {
            name: "Empty Email Policy".to_owned(),
            email: String::new(),
            timestamp_seconds: parent.time().seconds(),
            offset_minutes: 0,
        };
        let before = repository_snapshot(&repository);
        for name in [
            "",
            "\0name",
            "name<invalid>",
            "name\ninjected",
            "name\rinjected",
        ] {
            signature.name = name.to_owned();
            let error = discovered
                .commit_object(
                    parent.tree_id(),
                    &[parent.id()],
                    "validation",
                    &signature,
                    &signature,
                )
                .required_err("invalid identity must refuse");
            assert!(error.to_string().contains("signature"), "{error}");
            assert_eq!(repository_snapshot(&repository), before);
        }
        signature.name = "Empty Email Policy".to_owned();
        let error = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "message\0invalid",
                &signature,
                &signature,
            )
            .required_err("NUL message must refuse");
        assert!(error.to_string().contains("NUL"), "{error}");
        assert_eq!(repository_snapshot(&repository), before);
        let policy_path = fixture.path().join(".sd").join("config.json");
        fs::create_dir_all(policy_path.parent().required("policy parent"))
            .required("policy directory");
        fs::write(&policy_path, r#"{"version":1,"commit":{"blocked":"true"}}"#)
            .required("block commits");
        let protected = repository_snapshot(&repository);
        let error = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "blocked",
                &signature,
                &signature,
            )
            .required_err("empty email must retain commit policy");
        assert!(error.to_string().contains("commit.blocked"), "{error}");
        assert_eq!(repository_snapshot(&repository), protected);
        fs::write(
            &policy_path,
            r#"{"version":1,"commit":{"blocked":"false"}}"#,
        )
        .required("allow commits");
        let oid = discovered
            .commit_object(
                parent.tree_id(),
                &[parent.id()],
                "allowed",
                &signature,
                &signature,
            )
            .required("updated policy permits empty email");
        assert_eq!(
            repository
                .find_commit(oid)
                .required("allowed commit")
                .author()
                .email()
                .required("email"),
            ""
        );
        drop(parent);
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
    fn index_synchronize_cacheinfo_updates_many_paths_without_touching_unrelated_entries() {
        let (test_repository, repository) = committed_test_repository("index-sync-cacheinfo");
        commit_file(&repository, "change.txt", "before-change");
        commit_file(&repository, "remove.txt", "remove");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let unrelated = repository
            .blob(b"unrelated")
            .required("create unrelated blob");
        discovered
            .add_cacheinfo(0o100644, unrelated, Path::new("unrelated.txt"))
            .required("stage unrelated entry");
        let changed = repository
            .blob(b"after-change")
            .required("create changed blob");
        let added = repository.blob(b"added").required("create added blob");

        discovered
            .synchronize_cacheinfo(&[
                (PathBuf::from("change.txt"), Some((0o100755, changed))),
                (PathBuf::from("remove.txt"), None),
                (PathBuf::from("added.txt"), Some((0o100644, added))),
            ])
            .required("synchronize cacheinfo updates");

        assert_eq!(
            discovered
                .list_index_entries()
                .required("list synchronized entries"),
            vec![
                GitIndexEntry {
                    path: "added.txt".to_owned(),
                    oid: added,
                    mode: 0o100644,
                    stage: 0,
                },
                GitIndexEntry {
                    path: "change.txt".to_owned(),
                    oid: changed,
                    mode: 0o100755,
                    stage: 0,
                },
                GitIndexEntry {
                    path: "unrelated.txt".to_owned(),
                    oid: unrelated,
                    mode: 0o100644,
                    stage: 0,
                },
            ]
        );
        drop(repository);
    }

    #[test]
    fn index_synchronize_cacheinfo_validates_all_paths_before_writing() {
        let (test_repository, repository) =
            committed_test_repository("index-sync-cacheinfo-invalid");
        let discovered = GitRepository::discover(test_repository.path()).required("discover");
        let blob = repository.blob(b"valid").required("create valid blob");

        let error = discovered
            .synchronize_cacheinfo(&[
                (PathBuf::from("valid.txt"), Some((0o100644, blob))),
                (PathBuf::from("../outside"), Some((0o100644, blob))),
            ])
            .required_err("invalid batch path");

        assert!(error.to_string().contains("repository-relative"));
        assert!(discovered
            .list_index_entries()
            .required("list unchanged entries")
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
    fn sparse_worktree_status_preserves_staged_changes_and_real_deletions() {
        let (fixture, repository) = sparse_test_repository("sparse-status");
        let sdk =
            GitRepository::discover(fixture.path()).required("discover sparse status fixture");
        sdk.sparse_checkout_init_cone()
            .required("initialize sparse status");
        sdk.sparse_checkout_set_cone(&["src"])
            .required("select sparse src");
        let head = repository.head().required("read sparse HEAD").target();
        let mut index = repository.index().required("read sparse index");
        let mut entry = index
            .get_path(Path::new("docs/readme.md"), 0)
            .required("read skipped entry");
        entry.id = repository
            .blob(b"staged documentation\n")
            .required("stage sparse blob");
        index.add(&entry).required("preserve skipped staged entry");
        index.write().required("write sparse staged index");
        drop(index);
        fs::remove_file(fixture.path().join("README.md")).required("delete selected file");
        fs::write(
            fixture.path().join("src").join("main.rs"),
            b"local change\n",
        )
        .required("edit selected file");
        let index_bytes =
            fs::read(repository.path().join("index")).required("capture sparse index");

        let actual: Vec<_> = sdk
            .worktree_status()
            .required("read normalized sparse status")
            .into_iter()
            .map(|entry| (entry.path, entry.staged, entry.worktree))
            .collect();
        assert_eq!(
            actual,
            vec![
                ("README.md".to_owned(), vec![], vec![ChangeKind::Deleted]),
                (
                    "docs/readme.md".to_owned(),
                    vec![ChangeKind::Modified],
                    vec![]
                ),
                ("src/main.rs".to_owned(), vec![], vec![ChangeKind::Modified]),
            ]
        );
        assert_eq!(
            fs::read(repository.path().join("index")).required("read preserved sparse index"),
            index_bytes
        );
        assert_eq!(
            repository.head().required("read preserved HEAD").target(),
            head
        );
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
            vec!["src/../child"],
            vec!["src//child"],
            vec!["/src"],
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

    #[test]
    fn merge_commits_preserves_clean_deletion_with_other_conflict() {
        let (test_repository, repository) =
            committed_test_repository("merge-clean-deletion-conflict");
        commit_file(&repository, "clean.txt", "base clean\n");
        commit_file(&repository, "conflict.txt", "base conflict\n");
        let base = repository
            .head()
            .required("read clean-deletion merge base")
            .peel_to_commit()
            .required("find clean-deletion merge base")
            .id();
        repository
            .branch(
                "incoming",
                &repository
                    .head()
                    .required("read clean-deletion incoming HEAD")
                    .peel_to_commit()
                    .required("find clean-deletion incoming commit"),
                false,
            )
            .required("create clean-deletion incoming branch");

        fs::remove_file(
            repository
                .workdir()
                .required("clean-deletion test worktree")
                .join("clean.txt"),
        )
        .required("remove clean-deletion test file");
        let mut index = repository
            .index()
            .required("open clean-deletion ours index");
        index
            .remove_path(Path::new("clean.txt"))
            .required("stage clean-deletion ours remove");
        index.write().required("write clean-deletion ours index");
        commit_file(&repository, "conflict.txt", "ours conflict\n");
        let ours = repository
            .head()
            .required("read clean-deletion ours HEAD")
            .peel_to_commit()
            .required("find clean-deletion ours commit")
            .id();

        repository
            .set_head("refs/heads/incoming")
            .required("switch clean-deletion to incoming");
        repository
            .checkout_head(Some(CheckoutBuilder::default().force()))
            .required("checkout clean-deletion incoming");
        commit_file(&repository, "conflict.txt", "theirs conflict\n");
        let theirs = repository
            .head()
            .required("read clean-deletion theirs HEAD")
            .peel_to_commit()
            .required("find clean-deletion theirs commit")
            .id();
        let discovered = GitRepository::discover(test_repository.path())
            .required("discover clean-deletion merge repository");

        let result = discovered
            .merge_commits(base, ours, theirs)
            .required("merge clean deletion with conflict");
        let partial = repository
            .find_tree(result.partial_tree)
            .required("read clean-deletion partial tree");
        assert!(partial.get_path(Path::new("clean.txt")).is_err());
        assert!(result
            .conflicts
            .iter()
            .any(|conflict| conflict.path == "conflict.txt"));
        assert!(result.writes.iter().any(|write| write.path == "clean.txt"
            && write.bytes.is_none()
            && write.mode.is_none()));
        drop(partial);
        drop(repository);
    }

    #[test]
    fn progress_count_formats_percentage_and_handles_edge_cases() {
        assert_eq!(
            super::format_progress_count("Receiving objects", 42, 100, Some("1.5 MB".to_owned())),
            "Receiving objects 42/100 (42%, 1.5 MB)"
        );
        assert_eq!(
            super::format_progress_count("Resolving deltas", 0, 100, None),
            "Resolving deltas 0/100 (0%)"
        );
        assert_eq!(
            super::format_progress_count("Checking out files", 999, 1000, None),
            "Checking out files 999/1000 (99%)"
        );
        assert_eq!(
            super::format_progress_count("Checking out files", 1000, 1000, None),
            "Checking out files 1000/1000 (100%)"
        );
        assert_eq!(
            super::format_progress_count("Receiving objects", 0, 0, Some("0 B".to_owned())),
            "Receiving objects 0/0 (0 B)"
        );
        assert_eq!(
            super::format_progress_count("Resolving deltas", 120, 100, None),
            "Resolving deltas 120/100 (100%)"
        );
        assert_eq!(
            super::format_progress_count(
                "Receiving objects",
                5_595_000,
                11_190_000,
                Some("153.5 MB".to_owned()),
            ),
            "Receiving objects 5595000/11190000 (50%, 153.5 MB)"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_clone_longpaths_config_enables_by_default_and_honors_explicit_false() {
        let default_repo = TestRepository::new("windows-longpaths-default");
        let repo = Repository::init(default_repo.path()).required("init default longpaths repo");
        super::configure_windows_longpaths_for_new_repository(&repo)
            .required("enable core.longpaths on default clone");
        let local = repo
            .config()
            .required("open default repo config")
            .open_level(git2::ConfigLevel::Local)
            .required("open default repo local config");
        assert!(local
            .get_bool("core.longpaths")
            .required("read enabled core.longpaths"));

        let opt_out_repo = TestRepository::new("windows-longpaths-opt-out");
        let repo = Repository::init(opt_out_repo.path()).required("init opt-out longpaths repo");
        repo.config()
            .required("open opt-out repo config")
            .open_level(git2::ConfigLevel::Local)
            .required("open opt-out repo local config")
            .set_bool("core.longpaths", false)
            .required("set explicit core.longpaths=false");
        super::configure_windows_longpaths_for_new_repository(&repo)
            .required("honor explicit core.longpaths=false");
        let local = repo
            .config()
            .required("reopen opt-out repo config")
            .open_level(git2::ConfigLevel::Local)
            .required("reopen opt-out repo local config");
        assert!(!local
            .get_bool("core.longpaths")
            .required("read opt-out core.longpaths"));
    }

    #[test]
    fn clone_checkout_failure_reports_worktree_checkout_error() {
        let source_dir = TestRepository::new("clone-checkout-error-source");
        let source = Repository::init(source_dir.path()).required("init checkout-error source");
        let blob_id = source
            .blob(b"invalid checkout target\n")
            .required("write checkout-error blob");
        let mut raw_tree = b"100644 .git\0".to_vec();
        raw_tree.extend_from_slice(blob_id.as_bytes());
        let tree_id = source
            .odb()
            .required("open source odb")
            .write(git2::ObjectType::Tree, &raw_tree)
            .required("write raw tree with .git entry");
        let tree = source
            .find_tree(tree_id)
            .required("find raw checkout-error tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create checkout-error signature");
        source
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "commit path rejected during checkout",
                &tree,
                &[],
            )
            .required("commit checkout-error tree");
        source
            .set_head("refs/heads/main")
            .required("point source HEAD to main");

        let destination_parent = TestRepository::new("clone-checkout-error-dest");
        let destination = destination_parent.path().join("cloned");
        let source_url = source_dir
            .path()
            .to_str()
            .required("render source path for clone");
        let error = GitRepository::clone_repository(source_url, &destination)
            .err()
            .required("clone with rejected checkout path must fail");
        assert!(
            matches!(error, GitRepositoryError::Checkout(_)),
            "expected GitRepositoryError::Checkout, got: {error:?}"
        );
        let message = error.to_string();
        assert!(
            message.starts_with("could not check out worktree: "),
            "expected checkout error prefix, got: {message}"
        );
        assert!(
            message.contains(".git"),
            "expected checkout error to retain underlying path cause, got: {message}"
        );
    }

    #[test]
    fn clone_failure_preserves_file_appearing_in_target_dir_during_clone() {
        let destination_parent = TestRepository::new("clone-concurrent-file-dest");
        let destination = destination_parent.path().join("target");
        std::fs::create_dir_all(&destination).required("create empty clone destination");
        let concurrent_file = destination.join("user-note.txt");
        let missing_source = destination_parent.path().join("does-not-exist");
        let source_url = missing_source
            .to_str()
            .required("render missing source path");

        let result = GitRepository::clone_repository_authenticated_with_options_and_hook(
            source_url,
            &destination,
            None,
            None,
            None,
            || {
                std::fs::write(&concurrent_file, b"keep my work\n")
                    .required("simulate concurrent file written to target during clone");
            },
        );

        assert!(result.is_err(), "clone from missing source must fail");
        assert_eq!(
            std::fs::read(&concurrent_file)
                .required("file appearing in target dir during failed clone must survive"),
            b"keep my work\n"
        );
    }

    #[test]
    fn clone_publish_preserves_file_appearing_in_target_dir_during_successful_clone() {
        let source_dir = TestRepository::new("clone-concurrent-publish-source");
        let source = Repository::init(source_dir.path()).required("init publish source");
        std::fs::write(source_dir.path().join("README.md"), b"hello\n")
            .required("write source file");
        let mut index = source.index().required("open source index");
        index
            .add_path(Path::new("README.md"))
            .required("stage source file");
        index.write().required("write source index");
        let tree_id = index.write_tree().required("write source tree");
        let tree = source.find_tree(tree_id).required("find source tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create publish source signature");
        source
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "initial",
                &tree,
                &[],
            )
            .required("commit source tree");
        source
            .set_head("refs/heads/main")
            .required("point source HEAD");

        let destination_parent = TestRepository::new("clone-concurrent-publish-dest");
        let destination = destination_parent.path().join("target");
        std::fs::create_dir_all(&destination).required("create empty clone destination");
        let concurrent_file = destination.join("user-note.txt");
        let source_url = source_dir
            .path()
            .to_str()
            .required("render publish source path");

        let error = GitRepository::clone_repository_authenticated_with_options_and_hook(
            source_url,
            &destination,
            None,
            None,
            None,
            || {
                std::fs::write(&concurrent_file, b"keep concurrent file\n")
                    .required("simulate concurrent file written before publish");
            },
        )
        .err()
        .required("publish into concurrently populated target dir must fail");
        assert!(
            matches!(error, GitRepositoryError::Remote(ref details) if details.code == "NonEmptyCloneDestination"),
            "expected NonEmptyCloneDestination, got: {error:?}"
        );
        assert_eq!(
            std::fs::read(&concurrent_file)
                .required("concurrent file must remain untouched on publish refusal"),
            b"keep concurrent file\n"
        );
        let leftover_staging = std::fs::read_dir(destination_parent.path())
            .required("read destination parent")
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".sd-clone-staging-")
            });
        assert!(!leftover_staging, "staging directory must be cleaned up");
    }

    #[cfg(windows)]
    #[test]
    fn existing_windows_repo_without_longpaths_config_supports_long_paths_without_mutating_config()
    {
        let fixture = TestRepository::new("existing-windows-longpaths");
        let setup_repo =
            Repository::init(fixture.path()).required("init pre-existing long-path repository");
        let long_segments = [
            "tools",
            "industry_segment_alpha_0123456789abcdef",
            "classifier_segment_beta_0123456789abcdef",
            "pipeline_segment_gamma_0123456789abcdef",
            "feature_segment_delta_0123456789abcdef",
            "models_segment_epsilon_0123456789abcdef",
            "payload_segment_zeta_0123456789abcdef",
        ];
        let mut rel_path = PathBuf::new();
        for segment in long_segments {
            rel_path.push(segment);
        }
        rel_path.push("deep_existing_file.txt");
        let full_path = fixture.path().join(&rel_path);
        assert!(
            full_path.as_os_str().len() > 260,
            "fixture path must exceed Windows MAX_PATH (260), got {}",
            full_path.as_os_str().len()
        );
        let rel_git_path = rel_path.to_string_lossy().replace('\\', "/");

        // Commit the long-path file using a temporary local core.longpaths=true, then remove it
        // so the repository represents a pre-existing repo where core.longpaths is unset.
        {
            let mut local = setup_repo
                .config()
                .required("open setup config")
                .open_level(git2::ConfigLevel::Local)
                .required("open setup local config");
            local
                .set_bool("core.longpaths", true)
                .required("enable core.longpaths for fixture setup");
        }
        fs::create_dir_all(full_path.parent().required("long file parent"))
            .required("create long fixture directories");
        fs::write(&full_path, b"original long-path content\n").required("write long fixture file");
        let mut index = setup_repo.index().required("open setup index");
        index
            .add_path(Path::new(&rel_git_path))
            .required("stage long-path fixture");
        index.write().required("write setup index");
        let tree_id = index.write_tree().required("write setup tree");
        let tree = setup_repo.find_tree(tree_id).required("find setup tree");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create setup signature");
        let head = setup_repo
            .commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                "seed long-path file",
                &tree,
                &[],
            )
            .required("commit long-path fixture");
        setup_repo
            .set_head("refs/heads/main")
            .required("point setup HEAD to main");
        {
            let mut local = setup_repo
                .config()
                .required("reopen setup config")
                .open_level(git2::ConfigLevel::Local)
                .required("reopen setup local config");
            local
                .remove("core.longpaths")
                .required("remove core.longpaths so fixture starts unset");
        }
        drop(tree);
        drop(index);
        drop(setup_repo);

        let config_path = fixture.path().join(".git").join("config");
        let config_before = fs::read(&config_path).required("read .git/config before open");

        // Modify the tracked >260-character worktree file so status and diff must inspect it.
        fs::write(&full_path, b"modified long-path content\n")
            .required("modify tracked long-path file");

        let discovered = GitRepository::discover(fixture.path())
            .required("discover pre-existing long-path repository");
        let status_payload = crate::status::run(&[], fixture.path())
            .required("run status on pre-existing long-path repository");
        let status_files = status_payload["files"]
            .as_array()
            .required("status files array");
        assert!(
            status_files
                .iter()
                .any(|entry| entry["path"].as_str() == Some(rel_git_path.as_str())),
            "expected status to include modified >260-char path {rel_git_path}, got: {status_payload}"
        );

        let diff_entries = discovered
            .diff_commit_to_worktree(head)
            .required("diff pre-existing long-path repository");
        assert!(
            diff_entries
                .iter()
                .any(|entry| entry.new_path.as_deref() == Some(rel_git_path.as_str())),
            "expected diff to include modified >260-char path {rel_git_path}, got: {diff_entries:?}"
        );

        let diff_payload = crate::diff::run(&[], fixture.path())
            .required("run diff command on pre-existing long-path repository");
        let diff_text = diff_payload.to_string();
        assert!(
            diff_text.contains(&rel_git_path),
            "expected diff command output to include {rel_git_path}, got: {diff_text}"
        );

        let worktree_parent = TestRepository::new("existing-windows-longpaths-wt");
        let worktree_path = worktree_parent.path().join("linked");
        discovered
            .worktree_add_detached(&worktree_path, head)
            .required("check out linked worktree with >260-char path");
        assert_eq!(
            fs::read_to_string(worktree_path.join(&rel_path))
                .required("read linked worktree >260-char file")
                .trim_end(),
            "original long-path content"
        );

        let cow_worktree_parent = TestRepository::new("existing-windows-longpaths-cow-wt");
        let cow_worktree_path = cow_worktree_parent.path().join("linked-cow");
        discovered
            .worktree_add_detached_cow(&cow_worktree_path, head, None)
            .required("check out CoW linked worktree with >260-char path");
        assert_eq!(
            fs::read_to_string(cow_worktree_path.join(&rel_path))
                .required("read CoW linked worktree >260-char file")
                .trim_end(),
            "original long-path content"
        );

        let config_after = fs::read(&config_path).required("read .git/config after operations");
        assert_eq!(
            config_after, config_before,
            "opening and inspecting a pre-existing repository must not mutate .git/config"
        );
    }

    #[cfg(windows)]
    #[test]
    fn existing_windows_repo_with_explicit_longpaths_false_honors_opt_out() {
        let fixture = TestRepository::new("existing-windows-longpaths-opt-out");
        let setup_repo =
            Repository::init(fixture.path()).required("init opt-out long-path repository");
        {
            let mut local = setup_repo
                .config()
                .required("open opt-out setup config")
                .open_level(git2::ConfigLevel::Local)
                .required("open opt-out setup local config");
            local
                .set_bool("core.longpaths", false)
                .required("explicitly disable core.longpaths");
        }
        drop(setup_repo);

        let opened =
            super::open_native_repository(fixture.path()).required("open opt-out repository");
        let config = opened.config().required("read opt-out config");
        assert!(
            !config
                .get_bool("core.longpaths")
                .required("read effective core.longpaths"),
            "explicit local core.longpaths = false must override in-memory default"
        );
        match config.open_level(git2::ConfigLevel::App) {
            Err(error) => assert_eq!(
                error.code(),
                git2::ErrorCode::NotFound,
                "App config level must stay absent for ssh_transport compatibility"
            ),
            Ok(_) => panic!("expected App config level to remain NotFound"),
        }
    }

    #[test]
    fn checkout_reference_cas_rejects_late_dirty_worktree_under_lock() {
        let fixture = TestRepository::new("checkout-cas-late-dirty");
        let repo = Repository::init(fixture.path()).required("init late-dirty repo");
        let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid")
            .required("create signature");
        fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
        let mut idx = repo.index().required("open index");
        idx.add_path(Path::new("tracked.txt")).required("stage v1");
        idx.write().required("write index");
        let t1 = repo
            .find_tree(idx.write_tree().required("write tree 1"))
            .required("find tree 1");
        let c1 = repo
            .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
            .required("commit c1");
        repo.set_head("refs/heads/main").required("set head main");

        let b2 = repo.blob(b"v2\n").required("blob v2");
        let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
        tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
        let t2 = repo
            .find_tree(tb.write().required("write tree 2"))
            .required("find tree 2");
        let parent = repo.find_commit(c1).required("find c1");
        let c2 = repo
            .commit(None, &sig, &sig, "c2", &t2, &[&parent])
            .required("commit c2");
        drop(parent);
        drop(t2);
        drop(tb);
        drop(t1);
        drop(idx);
        drop(repo);

        // Simulate late worktree edit arriving before checkout acquires locks.
        fs::write(
            fixture.path().join("tracked.txt"),
            b"uncommitted-local-work\n",
        )
        .required("write dirty edit");

        let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
        let err = sdk
            .checkout_reference_cas("refs/heads/main", c1, c2, true)
            .required_err("checkout_reference_cas must reject dirty worktree under lock");
        assert!(
            err.to_string().contains("tracked.txt"),
            "expected dirty path in error, got: {err}"
        );
        assert_eq!(sdk.head_commit().required("read head"), c1);
        assert_eq!(
            fs::read(fixture.path().join("tracked.txt")).required("read preserved worktree"),
            b"uncommitted-local-work\n"
        );
    }

    #[test]
    fn materialize_checkout_filter_failure_preserves_live_worktree_before_deletions() {
        let fixture = TestRepository::new("checkout-filter-prestage");
        let repo = Repository::init(fixture.path()).required("init filter prestage repo");
        let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid")
            .required("create signature");
        fs::write(fixture.path().join("remove-me.txt"), b"keep-until-commit\n")
            .required("write remove-me");
        fs::write(fixture.path().join("stay.txt"), b"original-stay\n").required("write stay");
        let mut idx = repo.index().required("open index");
        idx.add_path(Path::new("remove-me.txt"))
            .required("stage remove-me");
        idx.add_path(Path::new("stay.txt")).required("stage stay");
        idx.write().required("write index");
        let t1 = repo
            .find_tree(idx.write_tree().required("write t1"))
            .required("find t1");
        let c1 = repo
            .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
            .required("commit c1");
        repo.set_head("refs/heads/main").required("set head");

        // Target commit deletes remove-me.txt and introduces a filtered file whose smudge fails.
        let mut tb = repo.treebuilder(None).required("treebuilder");
        let stay_v2 = repo.blob(b"updated-stay\n").required("blob stay v2");
        let attrs = repo
            .blob(b"z-filtered.txt filter=owned\n")
            .required("blob attrs");
        let filtered = repo.blob(b"payload\n").required("blob filtered");
        tb.insert(".gitattributes", attrs, 0o100644)
            .required("insert attrs");
        tb.insert("stay.txt", stay_v2, 0o100644)
            .required("insert stay");
        tb.insert("z-filtered.txt", filtered, 0o100644)
            .required("insert filtered");
        let t2 = repo
            .find_tree(tb.write().required("write t2"))
            .required("find t2");
        let parent = repo.find_commit(c1).required("find c1");
        let c2 = repo
            .commit(None, &sig, &sig, "c2", &t2, &[&parent])
            .required("commit c2");
        let prefix = crate::test_filter_fixture::checkout_filter_command_prefix();
        let mut cfg = repo.config().required("open config");
        cfg.set_str("filter.owned.smudge", &format!("{prefix} fail"))
            .required("set smudge fail");
        cfg.set_bool("filter.owned.required", true)
            .required("set required");
        drop(cfg);
        drop(parent);
        drop(t2);
        drop(tb);
        drop(t1);
        drop(idx);
        drop(repo);

        let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
        let err = sdk
            .checkout_reference_cas("refs/heads/main", c1, c2, true)
            .required_err("checkout must fail when target smudge filter fails");
        assert!(matches!(
            err,
            GitRepositoryError::CheckoutForm(CheckoutFormError::FilterFailed { .. })
        ));
        assert_eq!(
            fs::read(fixture.path().join("remove-me.txt"))
                .required("remove-me.txt must not be deleted before filters succeed"),
            b"keep-until-commit\n"
        );
        assert_eq!(
            fs::read(fixture.path().join("stay.txt"))
                .required("stay.txt must not be overwritten before filters succeed"),
            b"original-stay\n"
        );
        assert_eq!(sdk.head_commit().required("read head"), c1);
    }

    #[test]
    fn checkout_reference_cas_leaves_refs_unchanged_when_index_publish_fails() {
        let fixture = TestRepository::new("checkout-index-publish-fail");
        let repo = Repository::init(fixture.path()).required("init index-publish-fail repo");
        let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid")
            .required("create signature");
        fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
        let mut idx = repo.index().required("open index");
        idx.add_path(Path::new("tracked.txt")).required("stage v1");
        idx.write().required("write index");
        let t1 = repo
            .find_tree(idx.write_tree().required("write t1"))
            .required("find t1");
        let c1 = repo
            .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
            .required("commit c1");
        repo.set_head("refs/heads/main").required("set head");

        let b2 = repo.blob(b"v2\n").required("blob v2");
        let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
        tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
        let t2 = repo
            .find_tree(tb.write().required("write t2"))
            .required("find t2");
        let parent = repo.find_commit(c1).required("find c1");
        let c2 = repo
            .commit(None, &sig, &sig, "c2", &t2, &[&parent])
            .required("commit c2");
        drop(parent);
        drop(t2);
        drop(tb);
        drop(t1);
        drop(idx);
        drop(repo);

        let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
        let _guard = super::TestFailIndexPublishGuard::arm();
        let err = sdk
            .checkout_reference_cas("refs/heads/main", c1, c2, true)
            .required_err("checkout must fail when index publish fails");
        assert!(
            err.to_string().contains("injected index publish failure"),
            "unexpected error: {err}"
        );
        let refreshed = GitRepository::discover(fixture.path()).required("reopen repo");
        assert_eq!(
            refreshed.head_commit().required("head must remain at c1"),
            c1,
            "HEAD must not advance if index publication fails"
        );
        let main_ref = refreshed
            .resolve_reference("refs/heads/main")
            .required("resolve main");
        assert_eq!(
            main_ref.target,
            Some(c1),
            "branch ref must not advance if index publication fails"
        );
    }

    #[test]
    fn checkout_reference_cas_rolls_back_index_and_worktree_when_ref_commit_fails() {
        let fixture = TestRepository::new("checkout-ref-commit-fail");
        let repo = Repository::init(fixture.path()).required("init ref-commit-fail repo");
        repo.config()
            .required("open config")
            .set_bool("core.autocrlf", false)
            .required("disable autocrlf");
        let sig = Signature::now("Marcus Markiewicz", "marcusm@example.invalid")
            .required("create signature");
        fs::write(fixture.path().join("tracked.txt"), b"v1\n").required("write v1");
        let mut idx = repo.index().required("open index");
        idx.add_path(Path::new("tracked.txt")).required("stage v1");
        idx.write().required("write index");
        let t1 = repo
            .find_tree(idx.write_tree().required("write t1"))
            .required("find t1");
        let c1 = repo
            .commit(Some("refs/heads/main"), &sig, &sig, "c1", &t1, &[])
            .required("commit c1");
        repo.set_head("refs/heads/main").required("set head");

        let b2 = repo.blob(b"v2\n").required("blob v2");
        let mut tb = repo.treebuilder(Some(&t1)).required("treebuilder");
        tb.insert("tracked.txt", b2, 0o100644).required("insert v2");
        let t2 = repo
            .find_tree(tb.write().required("write t2"))
            .required("find t2");
        let parent = repo.find_commit(c1).required("find c1");
        let c2 = repo
            .commit(None, &sig, &sig, "c2", &t2, &[&parent])
            .required("commit c2");
        drop(parent);
        drop(t2);
        drop(tb);
        drop(t1);
        drop(idx);
        drop(repo);

        let sdk = GitRepository::discover(fixture.path()).required("discover sdk");
        let original_index =
            fs::read(fixture.path().join(".git").join("index")).required("snapshot original index");
        let _guard = super::TestFailRefCommitGuard::arm();
        let err = sdk
            .checkout_reference_cas("refs/heads/main", c1, c2, true)
            .required_err("checkout must fail when ref commit fails");
        assert!(
            err.to_string().contains("injected ref commit failure"),
            "unexpected error: {err}"
        );
        let refreshed = GitRepository::discover(fixture.path()).required("reopen repo");
        assert_eq!(refreshed.head_commit().required("head at c1"), c1);
        assert_eq!(
            fs::read(fixture.path().join("tracked.txt")).required("read rolled back worktree"),
            b"v1\n"
        );
        let entries = refreshed.list_index_entries().required("list index");
        let tracked = entries
            .iter()
            .find(|entry| entry.path == "tracked.txt")
            .required("tracked index entry");
        let c1_tree = refreshed.list_tree(c1).required("list c1 tree");
        let c1_blob = c1_tree
            .iter()
            .find(|entry| entry.path == "tracked.txt")
            .required("c1 blob")
            .oid;
        assert_eq!(tracked.oid, c1_blob, "index must be restored to c1");
        assert!(!original_index.is_empty());
    }
}

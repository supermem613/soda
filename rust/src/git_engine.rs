use std::fmt;
use std::path::{Path, PathBuf};

use git2::{
    ErrorCode, ObjectFormat as LibgitObjectFormat, Repository,
    RepositoryState as LibgitRepositoryState, Status as LibgitStatus, StatusOptions,
};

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

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

#[derive(Debug)]
pub enum GitRepositoryError {
    Discover(GitErrorDetails),
    Head(GitErrorDetails),
    Status(GitErrorDetails),
    NonUtf8Path,
    UnsupportedObjectFormat { format: ObjectFormat },
}

impl fmt::Display for GitRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discover(error) => write!(formatter, "could not discover repository: {error}"),
            Self::Head(error) => write!(formatter, "could not read repository HEAD: {error}"),
            Self::Status(error) => write!(formatter, "could not read worktree status: {error}"),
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
    pub worktree: Option<PathBuf>,
    pub bare: bool,
    pub object_format: ObjectFormat,
    pub head: Option<String>,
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
        let object_format = match repository.object_format() {
            LibgitObjectFormat::Sha1 => ObjectFormat::Sha1,
            _ => ObjectFormat::Sha256,
        };
        Self::validate_object_format(object_format)?;
        let head = match repository.head() {
            Ok(reference) => reference.target().map(|oid| oid.to_string()),
            Err(error) if error.code() == ErrorCode::UnbornBranch => None,
            Err(error) => return Err(GitRepositoryError::Head(error_details(error))),
        };
        let info = RepositoryInfo {
            git_dir: repository.path().to_path_buf(),
            worktree: repository.workdir().map(Path::to_path_buf),
            bare: repository.is_bare(),
            object_format,
            head,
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
        ChangeKind, GitRepository, GitRepositoryError, ObjectFormat, RepositoryInfo,
        RepositoryState, WorktreeEntry,
    };
    use git2::{Repository, Signature};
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
                .expect("system clock is before Unix epoch")
                .as_nanos();
            let path = PathBuf::from("target")
                .join("git-engine-tests")
                .join(format!("{name}-{unique}"));
            fs::create_dir_all(&path).expect("create test repository directory");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).expect("remove test repository");
        }
    }

    fn commit(repository: &Repository) {
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .expect("create test signature");
        let tree = repository.treebuilder(None).expect("create tree builder");
        let tree_id = tree.write().expect("write empty tree");
        let tree = repository.find_tree(tree_id).expect("find test tree");
        repository
            .commit(Some("HEAD"), &signature, &signature, "test", &tree, &[])
            .expect("create test commit");
    }

    fn commit_file(repository: &Repository, path: &str, contents: &str) {
        fs::write(
            repository
                .workdir()
                .expect("test repository has a worktree")
                .join(path),
            contents,
        )
        .expect("write tracked test file");
        let mut index = repository.index().expect("read test index");
        index
            .add_path(Path::new(path))
            .expect("stage tracked test file");
        let tree_id = index.write_tree().expect("write test tree");
        index.write().expect("write tracked test index");
        let tree = repository.find_tree(tree_id).expect("find test tree");
        let parent = repository
            .head()
            .expect("read test HEAD")
            .peel_to_commit()
            .expect("find test parent commit");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .expect("create test signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "test",
                &tree,
                &[&parent],
            )
            .expect("create test commit");
    }

    fn committed_test_repository(name: &str) -> (TestRepository, Repository) {
        let test_repository = TestRepository::new(name);
        let repository = Repository::init(test_repository.path()).expect("initialize repository");
        commit(&repository);
        (test_repository, repository)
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
        let repository = Repository::init(test_repository.path()).expect("initialize repository");
        commit(&repository);
        let nested_path = test_repository.path().join("nested");
        fs::create_dir(&nested_path).expect("create nested path");

        let discovered = GitRepository::discover(&nested_path).expect("discover repository");
        let info: &RepositoryInfo = discovered.info();

        assert_eq!(
            normalized_path(&info.git_dir),
            normalized_path(
                &fs::canonicalize(test_repository.path().join(".git"))
                    .expect("canonicalize git dir")
            )
        );
        let expected_worktree = normalized_path(
            &fs::canonicalize(test_repository.path()).expect("canonicalize worktree"),
        );
        assert_eq!(
            info.worktree.as_deref().map(normalized_path),
            Some(expected_worktree)
        );
        assert!(!info.bare);
        assert_eq!(info.object_format, ObjectFormat::Sha1);
        let head = info.head.as_deref().expect("committed HEAD is present");
        assert_eq!(head.len(), 40);
        assert!(head.chars().all(|character| character.is_ascii_hexdigit()));
        assert_eq!(info.state, RepositoryState::Clean);
    }

    #[test]
    fn discovers_unborn_head_without_error() {
        let test_repository = TestRepository::new("unborn");
        Repository::init(test_repository.path()).expect("initialize repository");

        let discovered =
            GitRepository::discover(test_repository.path()).expect("discover repository");

        assert_eq!(discovered.info().head, None);
        assert_eq!(discovered.info().state, RepositoryState::Clean);
    }

    #[test]
    fn rejects_sha256_through_the_discovery_validation_guard() {
        let error = GitRepository::validate_object_format(ObjectFormat::Sha256)
            .expect_err("SHA-256 must be rejected");

        assert!(matches!(
            error,
            GitRepositoryError::UnsupportedObjectFormat {
                format: ObjectFormat::Sha256
            }
        ));
    }

    #[test]
    fn clean_committed_repository_has_empty_worktree_status() {
        let (test_repository, repository) = committed_test_repository("status-clean");
        let discovered = GitRepository::discover(test_repository.path()).expect("discover");

        assert!(discovered
            .worktree_status()
            .expect("read worktree status")
            .is_empty());
        drop(repository);
    }

    #[test]
    fn tracked_file_modification_is_reported_as_worktree_modified() {
        let (test_repository, repository) = committed_test_repository("status-modified");
        commit_file(&repository, "tracked.txt", "before");
        fs::write(test_repository.path().join("tracked.txt"), "after")
            .expect("modify tracked test file");
        let discovered = GitRepository::discover(test_repository.path()).expect("discover");

        assert_eq!(
            discovered.worktree_status().expect("read worktree status"),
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
            .expect("write untracked test file");
        let discovered = GitRepository::discover(test_repository.path()).expect("discover");

        assert_eq!(
            discovered.worktree_status().expect("read worktree status"),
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
            .expect("write staged test file");
        let mut index = repository.index().expect("read test index");
        index
            .add_path(Path::new("staged.txt"))
            .expect("stage new test file");
        index.write().expect("write test index");
        let discovered = GitRepository::discover(test_repository.path()).expect("discover");

        assert_eq!(
            discovered.worktree_status().expect("read worktree status"),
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
        fs::write(test_repository.path().join("z.txt"), "z").expect("write z test file");
        fs::write(test_repository.path().join("a.txt"), "a").expect("write a test file");
        let discovered = GitRepository::discover(test_repository.path()).expect("discover");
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
            discovered.worktree_status().expect("read first status"),
            expected
        );
        assert_eq!(
            discovered.worktree_status().expect("read second status"),
            expected
        );
        drop(repository);
    }
}

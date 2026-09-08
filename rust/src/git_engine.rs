use std::fmt;
use std::path::{Path, PathBuf};

use git2::{
    ErrorCode, ObjectFormat as LibgitObjectFormat, Repository,
    RepositoryState as LibgitRepositoryState,
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum ObjectFormat {
    Sha1,
    Sha256,
}

#[derive(Debug)]
pub enum GitRepositoryError {
    Discover(GitErrorDetails),
    Head(GitErrorDetails),
    UnsupportedObjectFormat { format: ObjectFormat },
}

impl fmt::Display for GitRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Discover(error) => write!(formatter, "could not discover repository: {error}"),
            Self::Head(error) => write!(formatter, "could not read repository HEAD: {error}"),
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
    use super::{GitRepository, GitRepositoryError, ObjectFormat, RepositoryInfo, RepositoryState};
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
}

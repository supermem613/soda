use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::workspace_init::{initialize_or_adopt, RepoMeta};
use crate::workspace_paths::WorkspacePaths;

#[derive(Debug)]
pub enum LifecycleError {
    Invalid(String),
    Failed(String),
}

impl fmt::Display for LifecycleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for LifecycleError {}

pub fn run(
    command: &str,
    args: &[String],
    invocation_root: &Path,
) -> Result<Value, LifecycleError> {
    match command {
        "init" => init(invocation_root, args),
        "connect" => connect(invocation_root, args),
        "clone" => clone_repository(invocation_root, args),
        "uninit" => uninit(invocation_root, args),
        _ => Err(LifecycleError::Invalid(format!(
            "unsupported lifecycle command '{command}'"
        ))),
    }
}

pub fn init(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let repository_root = match args {
        [] => discover_worktree(invocation_root)?,
        [path] => resolve_existing_path(invocation_root, path, "repository")?,
        _ => return Err(usage("init [path]")),
    };
    let repository_root = discover_worktree(&repository_root)?;
    initialize(&repository_root)?;
    let repo_root = repository_root
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_owned();
    Ok(json!({
        "repoRoot": repo_root,
        "branch": "main",
    }))
}

pub fn connect(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let repository_root = discover_worktree(invocation_root)?;
    let remote = match args {
        [] => None,
        [source] => Some(resolve_remote_source(invocation_root, source)?),
        _ => return Err(usage("connect [repository-or-url]")),
    };

    let metadata = initialize(&repository_root)?;
    if let Some(remote) = remote {
        let repository = GitRepository::discover(&repository_root)
            .map_err(|error| failed(format!("could not open repository: {error}")))?;
        repository
            .connect_origin(&remote)
            .map_err(|error| failed(format!("could not connect repository: {error}")))?;
        Ok(json!([{
            "action": "connected",
            "repoId": metadata.repo_id,
            "repoPath": repository_root.to_string_lossy(),
            "originUrl": remote,
        }]))
    } else {
        Ok(initialized_output("connected", &repository_root, &metadata))
    }
}

pub fn clone_repository(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    let mut branch = None;
    let mut positionals = Vec::new();
    let mut arguments = args.iter();
    let mut literal = false;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--" if !literal => literal = true,
            "-b" if !literal => {
                if branch.is_some() {
                    return Err(invalid("clone accepts -b only once"));
                }
                let value = arguments
                    .next()
                    .ok_or_else(|| invalid("clone -b requires a branch"))?;
                if !git2::Reference::is_valid_name(&format!("refs/heads/{value}"))
                    || value.starts_with('-')
                {
                    return Err(invalid(format!("invalid clone branch '{value}'")));
                }
                branch = Some(value.as_str());
            }
            flag if !literal && flag.starts_with('-') => {
                return Err(invalid(format!("unknown clone flag '{flag}'")));
            }
            _ => positionals.push(argument),
        }
    }
    let (source, destination) = match positionals.as_slice() {
        [source] => {
            let url = resolve_clone_source(invocation_root, source)?;
            let destination = invocation_root.join(clone_name(&url).ok_or_else(|| {
                invalid("clone source does not provide a destination directory name")
            })?);
            (url, destination)
        }
        [source, destination] => (
            resolve_clone_source(invocation_root, source)?,
            resolve_destination(invocation_root, destination)?,
        ),
        _ => {
            return Err(usage(
                "clone [-b <branch>] <repository-or-url> [destination]",
            ))
        }
    };
    validate_clone_destination(&destination)?;
    let destination_was_present = destination.exists();

    crate::progress::phase("Cloning repository");
    let repository = match GitRepository::clone_repository_on_branch(&source, &destination, branch)
    {
        Ok(repository) => repository,
        Err(error) => {
            cleanup_created_destination(&destination, destination_was_present);
            return Err(failed(format!("could not clone repository: {error}")));
        }
    };
    let repository_root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| failed("cloned repository has no worktree".to_owned()))?;
    crate::progress::phase("Initializing workspace");
    let metadata = match initialize(&repository_root) {
        Ok(metadata) => metadata,
        Err(error) => {
            cleanup_created_destination(&destination, destination_was_present);
            return Err(error);
        }
    };
    if let Some(branch) = branch {
        if let Err(error) = crate::stream::run(
            &["bind".to_owned(), format!("origin/{branch}")],
            &repository_root,
        ) {
            cleanup_created_destination(&destination, destination_was_present);
            return Err(failed(format!("could not bind cloned branch: {error}")));
        }
    }

    Ok(json!([{
        "action": "cloned",
        "repoId": metadata.repo_id,
        "repoPath": repository_root.to_string_lossy(),
        "originUrl": source,
    }]))
}

pub fn uninit(invocation_root: &Path, args: &[String]) -> Result<Value, LifecycleError> {
    if !args.is_empty() {
        return Err(usage("uninit"));
    }
    let repository = GitRepository::discover(invocation_root)
        .map_err(|error| failed(format!("could not discover repository: {error}")))?;
    let paths = WorkspacePaths::from_common_git_dir(&repository.info().common_git_dir)
        .ok_or_else(|| failed("repository common git directory has no parent".to_owned()))?;
    let workspace_root = paths.root().to_path_buf();
    let repository_root = repository
        .info()
        .worktree
        .clone()
        .ok_or_else(|| failed("uninit requires a repository worktree".to_owned()))?;

    match fs::symlink_metadata(&workspace_root) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(failed(format!(
                "refusing to remove symbolic-link workspace {}",
                workspace_root.display()
            )));
        }
        Ok(metadata) if !metadata.is_dir() => {
            return Err(failed(format!(
                "refusing to remove non-directory workspace {}",
                workspace_root.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(json!([{
                "action": "uninitialized",
                "removed": false,
                "workspacePath": workspace_root.to_string_lossy(),
            }]));
        }
        Err(error) => {
            return Err(failed(format!(
                "could not inspect workspace {}: {error}",
                workspace_root.display()
            )));
        }
    }

    let interlock = crate::interlock::uninstall_git_interlock(&repository_root)
        .map_err(|error| failed(format!("could not uninstall git interlock: {error}")))?;
    fs::remove_dir_all(&workspace_root).map_err(|error| {
        failed(format!(
            "could not remove workspace {}: {error}",
            workspace_root.display()
        ))
    })?;
    let mut output = json!([{
        "action": "uninitialized",
        "removed": true,
        "workspacePath": workspace_root.to_string_lossy(),
    }]);
    if let Some(retained_path) = interlock.retained_configured_hooks_path {
        output[0]["interlock"] = json!({
            "retainedHooksPath": retained_path.to_string_lossy(),
        });
    }
    Ok(output)
}

fn initialize(repository_root: &Path) -> Result<RepoMeta, LifecycleError> {
    let metadata = initialize_or_adopt(repository_root, timestamp_now()?)
        .map_err(|error| failed(format!("could not initialize workspace: {error}")))?;
    crate::interlock::install_git_interlock(repository_root)
        .map_err(|error| failed(format!("could not install git interlock: {error}")))?;
    Ok(metadata)
}

fn discover_worktree(path: &Path) -> Result<PathBuf, LifecycleError> {
    let repository = GitRepository::discover(path)
        .map_err(|error| failed(format!("could not discover repository: {error}")))?;
    let info = repository.info();
    if info.bare {
        return Err(invalid("lifecycle commands require a non-bare repository"));
    }
    info.worktree
        .clone()
        .ok_or_else(|| invalid("lifecycle commands require a repository worktree"))
}

fn resolve_existing_path(
    invocation_root: &Path,
    raw: &str,
    kind: &str,
) -> Result<PathBuf, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid(format!("{kind} path must not be empty")));
    }
    let path = resolve_path(invocation_root, raw);
    let metadata = fs::metadata(&path).map_err(|error| {
        invalid(format!(
            "{kind} path {} is not accessible: {error}",
            path.display()
        ))
    })?;
    if !metadata.is_dir() {
        return Err(invalid(format!("{kind} path must be a directory")));
    }
    Ok(path)
}

fn resolve_destination(invocation_root: &Path, raw: &str) -> Result<PathBuf, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("clone destination must not be empty".to_owned()));
    }
    Ok(resolve_path(invocation_root, raw))
}

fn resolve_remote_source(invocation_root: &Path, raw: &str) -> Result<String, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("connect source must not be empty".to_owned()));
    }
    if is_supported_remote(raw) {
        return Ok(raw.to_owned());
    }
    if let Some(path) = local_source_path(invocation_root, raw)? {
        let _ = discover_worktree(&path)?;
        return Ok(path.to_string_lossy().into_owned());
    }
    Err(invalid(
        "connect source must be a repository path or a supported URL".to_owned(),
    ))
}

fn resolve_clone_source(invocation_root: &Path, raw: &str) -> Result<String, LifecycleError> {
    if raw.trim().is_empty() {
        return Err(invalid("clone source must not be empty".to_owned()));
    }
    if is_supported_remote(raw) {
        return Ok(raw.to_owned());
    }
    if let Some(path) = local_source_path(invocation_root, raw)? {
        let _ = discover_worktree(&path)?;
        return Ok(path.to_string_lossy().into_owned());
    }
    Err(invalid(
        "clone source must be a repository path or a supported URL".to_owned(),
    ))
}

fn local_source_path(invocation_root: &Path, raw: &str) -> Result<Option<PathBuf>, LifecycleError> {
    // Windows rejects URL syntax as a filename before remote resolution can run.
    if raw.contains("://") && is_supported_remote(raw) {
        return Ok(None);
    }
    let candidate = if let Some(path) = raw.strip_prefix("file://") {
        if path.is_empty() {
            return Err(invalid("file URL must include a path".to_owned()));
        }
        PathBuf::from(path.trim_start_matches('/'))
    } else {
        resolve_path(invocation_root, raw)
    };
    match fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_dir() => Ok(Some(candidate)),
        Ok(_) => Err(invalid(
            "local repository source must be a directory".to_owned(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if raw.starts_with("file://") {
                Err(invalid(format!(
                    "local repository source {} does not exist",
                    candidate.display()
                )))
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(invalid(format!(
            "could not inspect local repository source {}: {error}",
            candidate.display()
        ))),
    }
}

fn validate_clone_destination(destination: &Path) -> Result<(), LifecycleError> {
    if destination.exists() {
        let metadata = fs::metadata(destination).map_err(|error| {
            invalid(format!(
                "clone destination {} is not accessible: {error}",
                destination.display()
            ))
        })?;
        if !metadata.is_dir() {
            return Err(invalid("clone destination must be a directory".to_owned()));
        }
        let mut entries = fs::read_dir(destination).map_err(|error| {
            invalid(format!(
                "could not inspect clone destination {}: {error}",
                destination.display()
            ))
        })?;
        if entries
            .next()
            .transpose()
            .map_err(|error| {
                invalid(format!(
                    "could not inspect clone destination {}: {error}",
                    destination.display()
                ))
            })?
            .is_some()
        {
            return Err(invalid(
                "clone destination must not contain existing entries".to_owned(),
            ));
        }
    } else if let Some(parent) = destination.parent() {
        let metadata = fs::metadata(parent).map_err(|error| {
            invalid(format!(
                "clone destination parent {} is not accessible: {error}",
                parent.display()
            ))
        })?;
        if !metadata.is_dir() {
            return Err(invalid(
                "clone destination parent must be a directory".to_owned(),
            ));
        }
    }
    Ok(())
}

fn cleanup_created_destination(destination: &Path, was_present: bool) {
    if !was_present && destination.is_dir() {
        let _ = fs::remove_dir_all(destination);
    }
}

fn clone_name(source: &str) -> Option<String> {
    let source = source.trim_end_matches(['/', '\\']);
    let source = source.rsplit_once('/').map_or(source, |(_, value)| value);
    let source = source.rsplit_once('\\').map_or(source, |(_, value)| value);
    let source = source.strip_suffix(".git").unwrap_or(source);
    (!source.is_empty()).then(|| source.to_owned())
}

fn resolve_path(base: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn is_supported_remote(raw: &str) -> bool {
    if raw.starts_with("file://") {
        return false;
    }
    if ["https://", "http://", "ssh://", "git://"]
        .iter()
        .any(|prefix| raw.starts_with(prefix))
    {
        return true;
    }
    if is_windows_drive_source(raw) {
        return false;
    }
    raw.split_once(':').is_some_and(|(authority, path)| {
        !authority.is_empty()
            && !authority.contains(['/', '\\'])
            && !path.is_empty()
            && !path.starts_with("//")
    })
}

fn is_windows_drive_source(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn timestamp_now() -> Result<String, LifecycleError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

fn initialized_output(action: &str, repository_root: &Path, metadata: &RepoMeta) -> Value {
    json!([{
        "action": action,
        "repoId": metadata.repo_id,
        "repoPath": repository_root.to_string_lossy(),
    }])
}

fn usage(command: &str) -> LifecycleError {
    invalid(format!("usage: sd {command}"))
}

fn invalid(message: impl Into<String>) -> LifecycleError {
    LifecycleError::Invalid(message.into())
}

fn failed(message: impl Into<String>) -> LifecycleError {
    LifecycleError::Failed(message.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{render_at, INVALID_INPUT_EXIT_CODE, SUCCESS_EXIT_CODE};
    use git2::{Repository, Signature};
    use serde_json::Value;

    struct TestRepository {
        root: PathBuf,
    }

    impl TestRepository {
        fn new(name: &str) -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("test clock is before Unix epoch")
                .as_nanos();
            let root = PathBuf::from("target")
                .join("lifecycle-tests")
                .join(format!("{name}-{unique}"));
            fs::create_dir_all(&root).expect("create lifecycle test root");
            let root = fs::canonicalize(&root).expect("canonicalize lifecycle test root");
            let repository = Repository::init(&root).expect("initialize lifecycle test repo");
            fs::write(root.join("README"), b"lifecycle\n").expect("write lifecycle test file");
            let mut index = repository.index().expect("read lifecycle test index");
            index
                .add_path(Path::new("README"))
                .expect("stage lifecycle test file");
            let tree_id = index.write_tree().expect("write lifecycle test tree");
            index.write().expect("persist lifecycle test index");
            let tree = repository
                .find_tree(tree_id)
                .expect("find lifecycle test tree");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .expect("create lifecycle test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "lifecycle test",
                    &tree,
                    &[],
                )
                .expect("create lifecycle test commit");
            Self { root }
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).expect("remove lifecycle test repo");
        }
    }

    fn output_value(output: &crate::CliOutput) -> Value {
        serde_json::from_str(&output.stdout).expect("parse lifecycle output")
    }

    #[test]
    fn init_is_idempotent_and_uninit_removes_only_workspace_state() {
        let repository = TestRepository::new("init");
        let first = render_at(&repository.root, ["init"]);
        assert_eq!(first.exit_code, SUCCESS_EXIT_CODE);
        assert!(repository.root.join(".sd").is_dir());
        let first_value = output_value(&first);
        assert_eq!(first_value["data"]["branch"], "main");
        let repo_root = first_value["data"]["repoRoot"]
            .as_str()
            .expect("init repoRoot must be a string");
        assert!(!repo_root.is_empty());
        assert!(!repo_root.ends_with(['\\', '/']));

        let second = render_at(&repository.root, ["init"]);
        assert_eq!(second.exit_code, SUCCESS_EXIT_CODE);
        assert_eq!(output_value(&second)["data"], first_value["data"]);

        fs::write(repository.root.join("keep.txt"), b"keep\n").expect("write keep file");
        let uninit = render_at(&repository.root, ["uninit"]);
        assert_eq!(uninit.exit_code, SUCCESS_EXIT_CODE);
        assert!(!repository.root.join(".sd").exists());
        assert_eq!(
            fs::read(repository.root.join("keep.txt")).expect("read keep file"),
            b"keep\n"
        );
    }

    pub(crate) fn lifecycle_interlock_install_and_uninit_restores_prior_hooks_path() {
        let repository = TestRepository::new("interlock-lifecycle");
        let prior_hooks_path = repository.root.join("custom-hooks");
        let user_hook_path = prior_hooks_path.join("user-hook");
        fs::create_dir_all(&prior_hooks_path).expect("create prior hooks directory");
        fs::write(&user_hook_path, b"user hook\n").expect("write user hook");
        Repository::open(&repository.root)
            .expect("open lifecycle repository")
            .config()
            .expect("open lifecycle config")
            .set_str("core.hooksPath", "custom-hooks")
            .expect("set prior hooks path");

        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );

        let inspection =
            crate::interlock::inspect_git_interlock(&repository.root).expect("inspect interlock");
        assert_eq!(
            inspection.status,
            crate::interlock::GitInterlockStatus::Healthy
        );
        assert!(inspection
            .hooks
            .iter()
            .all(|hook| hook.exists && hook.matches));

        let workspace = WorkspacePaths::from_repo_root(&repository.root);
        let metadata =
            crate::interlock_meta::read_interlock_meta(&workspace.git_interlock_meta_path())
                .expect("read interlock metadata");
        assert_eq!(metadata.prior_hooks_path, "custom-hooks");

        let uninitialized = render_at(&repository.root, ["uninit"]);
        assert_eq!(
            uninitialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            uninitialized.stdout
        );
        let restored = Repository::open(&repository.root)
            .expect("reopen lifecycle repository")
            .config()
            .expect("open restored lifecycle config")
            .get_string("core.hooksPath")
            .expect("read restored hooks path");
        assert_eq!(restored, "custom-hooks");
        assert!(!workspace.git_interlock_hooks_dir().exists());
        assert!(user_hook_path.is_file());
        assert!(!workspace.root().exists());
    }

    #[test]
    fn uninit_retains_external_hooks_path_after_interlock_ownership_changes() {
        let repository = TestRepository::new("interlock-retain");
        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(
            initialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            initialized.stdout
        );

        let external_hooks_path = repository.root.join("external-hooks");
        let external_hook = external_hooks_path.join("pre-commit");
        fs::create_dir_all(&external_hooks_path).expect("create external hooks directory");
        fs::write(&external_hook, b"external hook\n").expect("write external hook");
        Repository::open(&repository.root)
            .expect("open retained-hooks repository")
            .config()
            .expect("open retained-hooks config")
            .set_str(
                "core.hooksPath",
                external_hooks_path
                    .to_str()
                    .expect("render external hooks path"),
            )
            .expect("take external hooks ownership");

        let uninitialized = render_at(&repository.root, ["uninit"]);
        assert_eq!(
            uninitialized.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            uninitialized.stdout
        );
        let retained = Repository::open(&repository.root)
            .expect("reopen retained-hooks repository")
            .config()
            .expect("open retained-hooks restored config")
            .get_string("core.hooksPath")
            .expect("read retained hooks path");
        assert_eq!(PathBuf::from(retained), external_hooks_path);
        assert_eq!(
            fs::read(&external_hook).expect("read retained external hook"),
            b"external hook\n"
        );
        assert!(!repository.root.join(".sd").exists());
    }

    #[test]
    fn invalid_clone_refuses_before_destination_mutation() {
        let repository = TestRepository::new("invalid-clone");
        let destination = repository.root.join("clone-destination");
        let output = render_at(
            &repository.root,
            [
                "clone",
                "not-a-supported-source",
                destination.to_str().unwrap(),
            ],
        );
        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(output_value(&output)["ok"], false);
        assert!(!destination.exists());
    }

    #[test]
    fn remote_urls_resolve_for_clone_and_connect() {
        let repository = TestRepository::new("remote-sources");
        for source in [
            "https://github.com/marcusm_microsoft/industry",
            "http://example.invalid/team/repository.git",
            "ssh://git@example.invalid/team/repository.git",
            "git://example.invalid/team/repository.git",
            "git@example.invalid:team/repository.git",
            "git@example.invalid:/srv/repository.git",
            "example.invalid:team/repository.git",
        ] {
            assert_eq!(
                resolve_clone_source(&repository.root, source)
                    .expect("resolve remote clone source"),
                source
            );
            assert_eq!(
                resolve_remote_source(&repository.root, source)
                    .expect("resolve remote connect source"),
                source
            );
        }
        assert!(is_supported_remote(
            "git@example.invalid:team/repository.git"
        ));
        assert!(!is_supported_remote("C:\\repo"));
        assert!(!is_supported_remote("C:/repo"));
        assert!(!is_supported_remote("C:repo"));
    }

    #[test]
    fn remote_url_connect_preserves_origin() {
        let repository = TestRepository::new("remote-connect");
        let source = "https://github.com/marcusm_microsoft/industry";
        let connected = render_at(&repository.root, ["connect", source]);
        assert_eq!(
            connected.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            connected.stdout
        );
        assert_eq!(output_value(&connected)["data"][0]["originUrl"], source);
        assert_eq!(
            Repository::open(&repository.root)
                .and_then(|repository| {
                    repository
                        .find_remote("origin")
                        .and_then(|remote| remote.url().map(str::to_owned))
                })
                .map_err(|error| error.to_string()),
            Ok(source.to_owned())
        );
    }

    #[test]
    fn local_clone_and_file_connect_use_native_git2() {
        let source = TestRepository::new("source");
        let destination_parent = TestRepository::new("destination-parent");
        let destination = destination_parent.root.join("copy");
        let source_text = source.root.to_string_lossy().into_owned();
        let cloned = render_at(
            &destination_parent.root,
            ["clone", source_text.as_str(), destination.to_str().unwrap()],
        );
        assert_eq!(cloned.exit_code, SUCCESS_EXIT_CODE, "{}", cloned.stdout);
        assert!(destination.join(".sd").is_dir());
        assert!(destination.join("README").is_file());

        let connected = render_at(&destination, ["connect", source.root.to_str().unwrap()]);
        assert_eq!(
            connected.exit_code, SUCCESS_EXIT_CODE,
            "{}",
            connected.stdout
        );
        let repository = Repository::open(&destination).expect("open connected repository");
        assert_eq!(
            repository
                .find_remote("origin")
                .expect("read connected origin")
                .url(),
            Ok(source.root.to_str().unwrap())
        );
    }

    #[test]
    fn lifecycle_invalid_shapes_keep_existing_workspace() {
        let repository = TestRepository::new("invalid-shapes");
        let initialized = render_at(&repository.root, ["init"]);
        assert_eq!(initialized.exit_code, SUCCESS_EXIT_CODE);
        let before =
            fs::read(repository.root.join(".sd").join("repo-id")).expect("read lifecycle identity");

        let invalid = render_at(&repository.root, ["uninit", "unexpected"]);
        assert_eq!(invalid.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(
            fs::read(repository.root.join(".sd").join("repo-id")).expect("read identity"),
            before
        );

        let failed = render_at(&repository.root, ["connect", ""]);
        assert_eq!(failed.exit_code, INVALID_INPUT_EXIT_CODE);
        assert_eq!(output_value(&failed)["command"], "connect");
        assert_eq!(output_value(&failed)["ok"], false);
    }
}

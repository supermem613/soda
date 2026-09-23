use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::git_engine::GitRepository;
use crate::update_process::SystemUpdateRunner;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UpdateStage {
    Sync,
    Build,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CommandInvocation {
    pub(crate) stage: UpdateStage,
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: PathBuf,
}

pub(crate) trait UpdateRunner {
    fn run(&mut self, invocation: &CommandInvocation) -> Result<(), String>;
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum UpdateError {
    Invalid(String),
    Failed(String),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) | Self::Failed(message) => formatter.write_str(message),
        }
    }
}

#[derive(Deserialize)]
struct PackageIdentity {
    name: String,
}

pub(crate) fn run(args: &[String], start_dir: &Path) -> Result<Value, UpdateError> {
    let mut runner = SystemUpdateRunner;
    run_with_runner(args, start_dir, &mut runner)
}

fn run_with_runner<R: UpdateRunner>(
    args: &[String],
    start_dir: &Path,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    if !args.is_empty() {
        return Err(UpdateError::Invalid("usage: sd update".to_owned()));
    }
    let soda_root = resolve_soda_root(start_dir)?;
    run_in_soda_root(&soda_root, runner)
}

fn resolve_soda_root(start_dir: &Path) -> Result<PathBuf, UpdateError> {
    let repository = GitRepository::discover(start_dir).map_err(|error| {
        UpdateError::Failed(format!("could not discover the Soda repository: {error}"))
    })?;
    let info = repository.info();
    if info.worktree.is_none() {
        return Err(UpdateError::Failed(
            "the Soda repository has no worktree".to_owned(),
        ));
    }
    let root = info
        .common_git_dir
        .parent()
        .ok_or_else(|| {
            UpdateError::Failed("could not resolve the main Soda repository root".to_owned())
        })?
        .canonicalize()
        .map_err(|error| {
            UpdateError::Failed(format!(
                "could not resolve the main Soda repository root: {error}"
            ))
        })?;
    let package_path = root.join("package.json");
    let package_bytes = fs::read(&package_path).map_err(|error| {
        UpdateError::Failed(format!(
            "could not read Soda package metadata {}: {error}",
            package_path.display()
        ))
    })?;
    let package: PackageIdentity = serde_json::from_slice(&package_bytes).map_err(|error| {
        UpdateError::Failed(format!(
            "could not parse Soda package metadata {}: {error}",
            package_path.display()
        ))
    })?;
    if package.name != "soda" {
        return Err(UpdateError::Failed(format!(
            "sd update must run in the Soda repository; package name at {} is {}",
            root.display(),
            package.name
        )));
    }
    Ok(root)
}

fn command_invocation(
    stage: UpdateStage,
    soda_root: &Path,
) -> Result<CommandInvocation, UpdateError> {
    let (program, args) = match stage {
        UpdateStage::Sync => sync_command(),
        UpdateStage::Build => build_command(),
    };
    Ok(CommandInvocation {
        stage,
        program,
        args,
        cwd: soda_root.to_path_buf(),
    })
}

#[cfg(windows)]
fn sync_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("cmd.exe"),
        ["/D", "/S", "/C", "sd sync"]
            .into_iter()
            .map(OsString::from)
            .collect(),
    )
}

#[cfg(not(windows))]
fn sync_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("sd"),
        [OsString::from("sync")].into_iter().collect(),
    )
}

#[cfg(windows)]
fn build_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("cmd.exe"),
        ["/D", "/S", "/C", "npm run build"]
            .into_iter()
            .map(OsString::from)
            .collect(),
    )
}

#[cfg(not(windows))]
fn build_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("npm"),
        ["run", "build"].into_iter().map(OsString::from).collect(),
    )
}

fn run_in_soda_root<R: UpdateRunner>(
    soda_root: &Path,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    let sync = command_invocation(UpdateStage::Sync, soda_root)?;
    runner
        .run(&sync)
        .map_err(|detail| UpdateError::Failed(format!("sd sync failed: {detail}")))?;

    let build = command_invocation(UpdateStage::Build, soda_root)?;
    runner
        .run(&build)
        .map_err(|detail| UpdateError::Failed(format!("npm run build failed: {detail}")))?;

    Ok(json!({
        "repoRoot": soda_root.display().to_string(),
        "synced": true,
        "built": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        command_invocation, run_in_soda_root, run_with_runner, CommandInvocation, UpdateError,
        UpdateRunner, UpdateStage,
    };
    use crate::test_support::Required;
    use std::collections::VecDeque;
    use std::ffi::OsString;
    use std::fs;
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[derive(Default)]
    struct RecordingRunner {
        calls: Vec<CommandInvocation>,
        outcomes: VecDeque<Result<(), String>>,
    }

    impl UpdateRunner for RecordingRunner {
        fn run(&mut self, invocation: &CommandInvocation) -> Result<(), String> {
            self.calls.push(invocation.clone());
            self.outcomes.pop_front().unwrap_or(Ok(()))
        }
    }

    struct TestSodaRepository {
        root: PathBuf,
    }

    impl TestSodaRepository {
        fn new() -> Self {
            static NEXT_ID: AtomicU64 = AtomicU64::new(0);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("soda-update-test-{}-{id}", std::process::id()));
            fs::create_dir_all(root.join("nested")).required("create test repository directory");
            let _repository = git2::Repository::init(&root).required("initialize test repository");
            fs::write(root.join("package.json"), br#"{"name":"soda"}"#)
                .required("write Soda package metadata");
            Self { root }
        }
    }

    impl Drop for TestSodaRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).required("remove test repository directory");
        }
    }

    #[test]
    fn sync_precedes_build_in_the_soda_repository() {
        let root = Path::new(r"C:\repos\soda");
        let mut runner = RecordingRunner::default();

        let _ = run_in_soda_root(root, &mut runner);

        assert_eq!(
            runner
                .calls
                .iter()
                .map(|call| call.stage)
                .collect::<Vec<_>>(),
            vec![UpdateStage::Sync, UpdateStage::Build]
        );
        assert!(runner.calls.iter().all(|call| call.cwd == root));
    }

    #[test]
    fn resolves_the_main_soda_repository_root_from_a_subdirectory() {
        let repository = TestSodaRepository::new();
        let nested = repository.root.join("nested");
        let expected = repository
            .root
            .canonicalize()
            .required("canonicalize test repository root");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner(&[], &nested, &mut runner).required("run update sequence");

        assert_eq!(result["repoRoot"], expected.display().to_string());
        assert_eq!(result["synced"], true);
        assert_eq!(result["built"], true);
        assert!(runner.calls.iter().all(|call| call.cwd == expected));
    }

    #[test]
    fn rejects_non_soda_repository_before_running_commands() {
        let repository = TestSodaRepository::new();
        fs::write(repository.root.join("package.json"), br#"{"name":"other"}"#)
            .required("write non-Soda package metadata");
        let nested = repository.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner(&[], &nested, &mut runner);

        assert_eq!(
            result,
            Err(UpdateError::Failed(format!(
                "sd update must run in the Soda repository; package name at {} is other",
                repository
                    .root
                    .canonicalize()
                    .required("canonicalize repository root")
                    .display()
            )))
        );
        assert!(runner.calls.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn sync_invocation_uses_the_soda_cli_from_path() {
        let root = Path::new(r"C:\repos\soda");
        let invocation =
            command_invocation(UpdateStage::Sync, root).required("create sync invocation");

        assert_eq!(invocation.program, OsString::from("cmd.exe"));
        assert_eq!(
            invocation.args,
            ["/D", "/S", "/C", "sd sync"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(invocation.cwd, root);
    }

    #[cfg(not(windows))]
    #[test]
    fn sync_invocation_uses_the_soda_cli_from_path() {
        let root = Path::new("/repos/soda");
        let invocation =
            command_invocation(UpdateStage::Sync, root).required("create sync invocation");

        assert_eq!(invocation.program, OsString::from("sd"));
        assert_eq!(invocation.args, vec![OsString::from("sync")]);
        assert_eq!(invocation.cwd, root);
    }

    #[cfg(windows)]
    #[test]
    fn build_invocation_runs_the_canonical_npm_build_script() {
        let root = Path::new(r"C:\repos\soda");
        let invocation =
            command_invocation(UpdateStage::Build, root).required("create build invocation");

        assert_eq!(invocation.program, OsString::from("cmd.exe"));
        assert_eq!(
            invocation.args,
            ["/D", "/S", "/C", "npm run build"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(invocation.cwd, root);
    }

    #[cfg(not(windows))]
    #[test]
    fn build_invocation_runs_the_canonical_npm_build_script() {
        let root = Path::new("/repos/soda");
        let invocation =
            command_invocation(UpdateStage::Build, root).required("create build invocation");

        assert_eq!(invocation.program, OsString::from("npm"));
        assert_eq!(
            invocation.args,
            ["run", "build"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(invocation.cwd, root);
    }

    #[test]
    fn sync_failure_prevents_the_build() {
        let root = Path::new(r"C:\repos\soda");
        let mut runner = RecordingRunner {
            outcomes: VecDeque::from([Err("exit code 23".to_owned())]),
            ..RecordingRunner::default()
        };

        let result = run_in_soda_root(root, &mut runner);

        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].stage, UpdateStage::Sync);
        assert_eq!(
            result,
            Err(super::UpdateError::Failed(
                "sd sync failed: exit code 23".to_owned()
            ))
        );
    }

    #[test]
    fn build_failure_is_returned_after_sync_succeeds() {
        let root = Path::new(r"C:\repos\soda");
        let mut runner = RecordingRunner {
            outcomes: VecDeque::from([Ok(()), Err("exit code 7".to_owned())]),
            ..RecordingRunner::default()
        };

        let result = run_in_soda_root(root, &mut runner);

        assert_eq!(
            runner
                .calls
                .iter()
                .map(|call| call.stage)
                .collect::<Vec<_>>(),
            vec![UpdateStage::Sync, UpdateStage::Build]
        );
        assert_eq!(
            result,
            Err(super::UpdateError::Failed(
                "npm run build failed: exit code 7".to_owned()
            ))
        );
    }
}

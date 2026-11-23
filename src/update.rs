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

#[derive(Deserialize)]
struct CargoIdentity {
    package: PackageIdentity,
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
    let executable = std::env::current_exe().map_err(|error| {
        UpdateError::Failed(format!(
            "could not locate the native Soda executable: {error}"
        ))
    })?;
    run_with_runner_from(args, start_dir, &executable, runner)
}

fn run_with_runner_from<R: UpdateRunner>(
    args: &[String],
    start_dir: &Path,
    executable: &Path,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    if !args.is_empty() {
        return Err(UpdateError::Invalid("usage: sd update".to_owned()));
    }
    let soda_root = resolve_soda_root(start_dir, executable)?;
    run_in_soda_root(&soda_root, runner)
}

fn resolve_soda_root(start_dir: &Path, executable: &Path) -> Result<PathBuf, UpdateError> {
    let executable_dir = executable.parent();
    let mut last_discovery_error = None;
    let mut package_identity_error = None;
    let mut explicit_source_error = false;

    for candidate in [executable_dir, Some(start_dir)].into_iter().flatten() {
        match GitRepository::discover(candidate) {
            Ok(repository) => match resolve_soda_root_from_repository(repository) {
                Ok(root) => return Ok(root),
                Err(error) => {
                    let detail = error.to_string();
                    if detail.contains("sd update must run in the Soda repository") {
                        package_identity_error = Some(error);
                    } else {
                        explicit_source_error = true;
                    }
                }
            },
            Err(error) => last_discovery_error = Some(error),
        }
    }

    if let Some(error) = package_identity_error {
        return Err(error);
    }
    if explicit_source_error {
        return Err(UpdateError::Failed(
            "sd update requires a Soda source checkout; no valid Soda source checkout was found from the native executable or launch directory".to_owned(),
        ));
    }

    let detail = last_discovery_error
        .map(|error| error.to_string())
        .unwrap_or_else(|| "no repository was found".to_owned());
    Err(UpdateError::Failed(format!(
        "sd update requires a Soda source checkout; no repository was found from the native executable or launch directory: {detail}"
    )))
}

fn resolve_soda_root_from_repository(repository: GitRepository) -> Result<PathBuf, UpdateError> {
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
    let package_path = root.join("Cargo.toml");
    let package_text = fs::read_to_string(&package_path).map_err(|error| {
        UpdateError::Failed(format!(
            "could not read Soda Cargo metadata {}: {error}",
            package_path.display()
        ))
    })?;
    let manifest: CargoIdentity = toml::from_str(&package_text).map_err(|error| {
        UpdateError::Failed(format!(
            "could not parse Soda Cargo metadata {}: {error}",
            package_path.display()
        ))
    })?;
    if manifest.package.name != "soda-rs" {
        return Err(UpdateError::Failed(format!(
            "sd update must run in the Soda repository; package name at {} is {}",
            root.display(),
            manifest.package.name
        )));
    }
    Ok(root)
}

fn command_invocation(
    stage: UpdateStage,
    soda_root: &Path,
) -> Result<CommandInvocation, UpdateError> {
    let (program, args) = match stage {
        UpdateStage::Sync => sync_command()?,
        UpdateStage::Build => build_command(),
    };
    Ok(CommandInvocation {
        stage,
        program,
        args,
        cwd: soda_root.to_path_buf(),
    })
}

fn sync_command() -> Result<(OsString, Vec<OsString>), UpdateError> {
    let executable = std::env::current_exe().map_err(|error| {
        UpdateError::Failed(format!(
            "could not locate the native Soda executable: {error}"
        ))
    })?;
    Ok((
        executable.into_os_string(),
        [OsString::from("sync")].into_iter().collect(),
    ))
}

fn build_command() -> (OsString, Vec<OsString>) {
    (
        OsString::from("cargo"),
        ["build", "--release", "--package", "soda-rs", "--bin", "sd"]
            .into_iter()
            .map(OsString::from)
            .collect(),
    )
}

fn run_in_soda_root<R: UpdateRunner>(
    soda_root: &Path,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    let sync = command_invocation(UpdateStage::Sync, soda_root)?;
    crate::progress::phase("Syncing Soda");
    runner
        .run(&sync)
        .map_err(|detail| UpdateError::Failed(format!("sd sync failed: {detail}")))?;

    let build = command_invocation(UpdateStage::Build, soda_root)?;
    crate::progress::phase("Building Soda");
    runner
        .run(&build)
        .map_err(|detail| UpdateError::Failed(format!("cargo build failed: {detail}")))?;

    Ok(json!({
        "repoRoot": soda_root.display().to_string(),
        "synced": true,
        "built": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        command_invocation, resolve_soda_root, run_in_soda_root, run_with_runner_from,
        CommandInvocation, UpdateError, UpdateRunner, UpdateStage,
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
            fs::write(
                root.join("Cargo.toml"),
                "[package]\nname = \"soda-rs\"\nversion = \"0.1.0\"\n",
            )
            .required("write Soda Cargo metadata");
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

        let (_, phases) =
            crate::progress::capture("update", || run_in_soda_root(root, &mut runner));

        assert_eq!(
            runner
                .calls
                .iter()
                .map(|call| call.stage)
                .collect::<Vec<_>>(),
            vec![UpdateStage::Sync, UpdateStage::Build]
        );
        assert!(runner.calls.iter().all(|call| call.cwd == root));
        assert_eq!(phases, ["Syncing Soda", "Building Soda"]);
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

        let result =
            run_with_runner_from(&[], &nested, &repository.root.join("sd.exe"), &mut runner)
                .required("run update sequence");

        assert_eq!(result["repoRoot"], expected.display().to_string());
        assert_eq!(result["synced"], true);
        assert_eq!(result["built"], true);
        assert!(runner.calls.iter().all(|call| call.cwd == expected));
    }

    #[test]
    fn resolves_the_main_soda_checkout_from_a_linked_worktree_executable() {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let outside =
            std::env::temp_dir().join(format!("soda-update-outside-{}-{id}", std::process::id()));
        fs::create_dir_all(&outside).required("create launch directory outside checkout");
        let source = TestSodaRepository::new();
        let repository = git2::Repository::open(&source.root).required("open source repository");
        let mut index = repository.index().required("open source index");
        index
            .add_path(Path::new("Cargo.toml"))
            .required("stage source manifest");
        index.write().required("write source index");
        let tree_id = index.write_tree().required("write source tree");
        let tree = repository.find_tree(tree_id).required("read source tree");
        let signature = git2::Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create source signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "source", &tree, &[])
            .required("commit source manifest");
        let worktree = source.root.join("worktree");
        repository
            .worktree("update-source", &worktree, None)
            .required("create linked source worktree");
        let expected = source
            .root
            .canonicalize()
            .required("canonicalize source checkout");

        let result = resolve_soda_root(&outside, &worktree.join("sd.exe"));

        fs::remove_dir_all(&outside).required("remove launch directory outside checkout");
        assert_eq!(result, Ok(expected));
    }

    #[test]
    fn falls_back_to_launch_directory_after_a_non_soda_executable_repository() {
        let non_soda = TestSodaRepository::new();
        fs::write(
            non_soda.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write non-Soda Cargo metadata");
        let soda = TestSodaRepository::new();
        let nested = soda.root.join("nested");
        let expected = soda
            .root
            .canonicalize()
            .required("canonicalize source checkout");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(&[], &nested, &non_soda.root.join("sd.exe"), &mut runner)
            .required("fall back to the launch-directory source checkout");

        assert_eq!(result["repoRoot"], expected.display().to_string());
        assert!(runner.calls.iter().all(|call| call.cwd == expected));
    }

    #[test]
    fn missing_soda_manifest_requires_a_source_checkout() {
        let repository = TestSodaRepository::new();
        fs::remove_file(repository.root.join("Cargo.toml")).required("remove manifest");
        let nested = repository.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result =
            run_with_runner_from(&[], &nested, &repository.root.join("sd.exe"), &mut runner);

        assert_eq!(
            result,
            Err(UpdateError::Failed(
                "sd update requires a Soda source checkout; no valid Soda source checkout was found from the native executable or launch directory".to_owned()
            ))
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn non_soda_package_rejection_takes_precedence_over_missing_metadata() {
        let missing_manifest = TestSodaRepository::new();
        fs::remove_file(missing_manifest.root.join("Cargo.toml"))
            .required("remove executable-repository manifest");

        let non_soda = TestSodaRepository::new();
        fs::write(
            non_soda.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write launch-repository non-Soda metadata");
        let nested = non_soda.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &nested,
            &missing_manifest.root.join("sd.exe"),
            &mut runner,
        );
        let root = non_soda
            .root
            .canonicalize()
            .required("canonicalize non-Soda repository root");

        assert_eq!(
            result,
            Err(UpdateError::Failed(format!(
                "sd update must run in the Soda repository; package name at {} is other",
                root.display()
            )))
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn updates_a_native_cargo_checkout() {
        let repository = TestSodaRepository::new();
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &repository.root,
            &repository.root.join("sd.exe"),
            &mut runner,
        )
        .required("update native Cargo checkout");

        assert_eq!(result["synced"], true);
        assert_eq!(result["built"], true);
        assert_eq!(runner.calls[1].program, OsString::from("cargo"));
        assert_eq!(
            runner.calls[1].args,
            ["build", "--release", "--package", "soda-rs", "--bin", "sd"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn rejects_non_soda_repository_before_running_commands() {
        let repository = TestSodaRepository::new();
        fs::write(
            repository.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write non-Soda Cargo metadata");
        let nested = repository.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result =
            run_with_runner_from(&[], &nested, &repository.root.join("sd.exe"), &mut runner);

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

    #[test]
    fn sync_invocation_uses_the_current_native_cli() {
        let root = Path::new("/repos/soda");
        let invocation =
            command_invocation(UpdateStage::Sync, root).required("create sync invocation");

        assert_eq!(
            invocation.program,
            std::env::current_exe()
                .required("locate native executable")
                .into_os_string()
        );
        assert_eq!(invocation.args, vec![OsString::from("sync")]);
        assert_eq!(invocation.cwd, root);
    }

    #[test]
    fn build_invocation_runs_the_native_cargo_build() {
        let root = Path::new("/repos/soda");
        let invocation =
            command_invocation(UpdateStage::Build, root).required("create build invocation");

        assert_eq!(invocation.program, OsString::from("cargo"));
        assert_eq!(
            invocation.args,
            ["build", "--release", "--package", "soda-rs", "--bin", "sd"]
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
                "cargo build failed: exit code 7".to_owned()
            ))
        );
    }
}

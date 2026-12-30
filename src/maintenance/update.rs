use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::config::{ConfigKey, ConfigResolver};
use crate::git_engine::GitRepository;
pub(crate) use crate::update_process::{
    build_command, CommandInvocation, SystemUpdateRunner, UpdateRunner, UpdateStage,
};

mod source;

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

fn parse_cargo_package_name(manifest: &str) -> Result<String, String> {
    let mut in_package = false;
    for raw_line in manifest.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            // Strip any trailing `#` comment on a table header line.
            let header = line.split('#').next().unwrap_or("").trim();
            in_package = header == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "name" {
            continue;
        }
        return parse_toml_string_literal(value.trim());
    }
    Err("missing [package].name".to_owned())
}

fn parse_toml_string_literal(raw: &str) -> Result<String, String> {
    let mut chars = raw.chars();
    let quote = match chars.next() {
        Some('"') => '"',
        Some('\'') => '\'',
        _ => return Err("expected string literal for [package].name".to_owned()),
    };
    let mut out = String::new();
    let mut escaped = false;
    let mut closed = false;
    for ch in chars.by_ref() {
        if quote == '"' && escaped {
            match ch {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => return Err(format!("unsupported escape sequence \\{other}")),
            }
            escaped = false;
            continue;
        }
        if quote == '"' && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == quote {
            closed = true;
            break;
        }
        out.push(ch);
    }
    if !closed {
        return Err("unterminated string literal for [package].name".to_owned());
    }
    let trailing = chars.as_str().trim();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return Err("unexpected trailing tokens after [package].name".to_owned());
    }
    Ok(out)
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
    let home_dir = crate::config::platform_home_dir()
        .map_err(|error| UpdateError::Failed(error.to_string()))?;
    run_with_runner_from(
        args,
        start_dir,
        &executable,
        &home_dir,
        compiled_build_source_root(),
        runner,
    )
}

fn compiled_build_source_root() -> Option<&'static Path> {
    option_env!("SODA_BUILD_SOURCE_ROOT")
        .filter(|value| !value.is_empty())
        .map(Path::new)
}

fn run_with_runner_from<R: UpdateRunner>(
    args: &[String],
    _start_dir: &Path,
    executable: &Path,
    home_dir: &Path,
    build_source_root: Option<&Path>,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    let preview = match args {
        [] => false,
        [flag] if flag == "-n" => true,
        _ => return Err(UpdateError::Invalid("usage: sd update [-n]".to_owned())),
    };
    let soda_root = {
        let _span = crate::perf::span("update:find-checkout");
        resolve_soda_root(executable, home_dir, build_source_root)?
    };
    if preview {
        // INVARIANT: A preview never uses the runner, so it cannot sync, build, or install.
        return Ok(json!({
            "repoRoot": soda_root.display().to_string(),
            "dryRun": true,
            "current": installed_binary_is_current(executable, build_source_root, &soda_root),
            "synced": false,
            "built": false,
            "installed": false,
        }));
    }
    run_in_soda_root(&soda_root, executable, build_source_root, runner)
}

fn resolve_soda_root(
    executable: &Path,
    home_dir: &Path,
    build_source_root: Option<&Path>,
) -> Result<PathBuf, UpdateError> {
    let mut last_discovery_error = None;
    let mut package_identity_error = None;
    let mut explicit_source_error = false;

    // INVARIANT: Never probe the untrusted launch working directory. Only explicit
    // profile config, compile-time build provenance, or the executable's own checkout
    // may supply the Cargo project built by `sd update`.
    if let Some(root) = resolve_configured_source_root(home_dir)? {
        return Ok(root);
    }

    if let Some(build_root) = build_source_root {
        if let Ok(repository) = GitRepository::discover(build_root) {
            if let Ok(root) = resolve_soda_root_from_repository(repository) {
                return Ok(root);
            }
        }
    }

    if let Some(executable_dir) = executable.parent() {
        if let Some(root) = probe_candidate_root(
            executable_dir,
            &mut package_identity_error,
            &mut explicit_source_error,
            &mut last_discovery_error,
        ) {
            return Ok(root);
        }
    }

    if let Some(error) = package_identity_error {
        return Err(error);
    }
    if explicit_source_error {
        return Err(UpdateError::Failed(
            "sd update requires a Soda source checkout; no valid Soda source checkout was found from update.sourceRoot, build provenance, or the native executable; configure one with `sd config set -p update.sourceRoot <path>`".to_owned(),
        ));
    }

    let detail = last_discovery_error.unwrap_or_else(|| "no repository was found".to_owned());
    Err(UpdateError::Failed(format!(
        "sd update requires a Soda source checkout; no repository was found from update.sourceRoot, build provenance, or the native executable: {detail}; configure one with `sd config set -p update.sourceRoot <path>`"
    )))
}

fn probe_candidate_root(
    candidate: &Path,
    package_identity_error: &mut Option<UpdateError>,
    explicit_source_error: &mut bool,
    last_discovery_error: &mut Option<String>,
) -> Option<PathBuf> {
    match GitRepository::discover(candidate) {
        Ok(repository) => match resolve_soda_root_from_repository(repository) {
            Ok(root) => Some(root),
            Err(error) => {
                let detail = error.to_string();
                if detail.contains("sd update must run in the Soda repository") {
                    *package_identity_error = Some(error);
                } else {
                    *explicit_source_error = true;
                }
                None
            }
        },
        Err(error) => {
            *last_discovery_error = Some(error.to_string());
            None
        }
    }
}

fn resolve_configured_source_root(home_dir: &Path) -> Result<Option<PathBuf>, UpdateError> {
    let resolver = ConfigResolver::new(home_dir.to_path_buf(), None, BTreeMap::new());
    let Some(resolved) = resolver
        .resolve(ConfigKey::UpdateSourceRoot)
        .map_err(|error| UpdateError::Failed(error.to_string()))?
    else {
        return Ok(None);
    };
    let configured = Path::new(&resolved.value);
    if !configured.is_absolute() {
        return Err(UpdateError::Failed(format!(
            "configured update.sourceRoot '{}' must be an absolute path; update or unset it with `sd config set -p update.sourceRoot <path>` or `sd config unset -p update.sourceRoot`",
            resolved.value
        )));
    }
    let repository = GitRepository::discover(configured).map_err(|error| {
        UpdateError::Failed(format!(
            "configured update.sourceRoot '{}' is not a valid Soda source checkout: {error}; update or unset it with `sd config set -p update.sourceRoot <path>` or `sd config unset -p update.sourceRoot`",
            resolved.value
        ))
    })?;
    resolve_soda_root_from_repository(repository)
        .map(Some)
        .map_err(|error| {
            UpdateError::Failed(format!(
                "configured update.sourceRoot '{}' is not a valid Soda source checkout: {error}; update or unset it with `sd config set -p update.sourceRoot <path>` or `sd config unset -p update.sourceRoot`",
                resolved.value
            ))
        })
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
    let package_name = parse_cargo_package_name(&package_text).map_err(|error| {
        UpdateError::Failed(format!(
            "could not parse Soda Cargo metadata {}: {error}",
            package_path.display()
        ))
    })?;
    if package_name != "soda-rs" {
        return Err(UpdateError::Failed(format!(
            "sd update must run in the Soda repository; package name at {} is {package_name}",
            root.display(),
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

fn verify_soda_checkout(soda_root: &Path) -> Result<PathBuf, UpdateError> {
    let expected = soda_root.canonicalize().map_err(|error| {
        UpdateError::Failed(format!(
            "could not verify Soda checkout {}: {error}",
            soda_root.display()
        ))
    })?;
    let repository = GitRepository::discover(&expected).map_err(|error| {
        UpdateError::Failed(format!(
            "Soda checkout {} is no longer a valid Git repository after sync: {error}",
            expected.display()
        ))
    })?;
    let resolved = resolve_soda_root_from_repository(repository)?;
    if resolved != expected {
        return Err(UpdateError::Failed(format!(
            "Soda checkout root changed during sync from {} to {}",
            expected.display(),
            resolved.display()
        )));
    }
    Ok(resolved)
}

fn installed_binary_is_current(
    executable: &Path,
    build_source_root: Option<&Path>,
    verified_root: &Path,
) -> bool {
    let _span = crate::perf::span("update:check-binary");
    // Cargo installs into <root>/bin. A checkout build does not prove installation.
    let installed = Path::new("bin").join(format!("sd{}", std::env::consts::EXE_SUFFIX));
    executable.ends_with(installed)
        && executable.is_file()
        // A moved checkout needs a new binary with the updated discovery path.
        && build_source_root.is_none_or(|path| path.canonicalize().is_ok_and(|root| root == verified_root))
        && source::fingerprint(verified_root)
            .is_ok_and(|fingerprint| fingerprint == env!("SODA_BUILD_FINGERPRINT"))
}

fn run_in_soda_root<R: UpdateRunner>(
    soda_root: &Path,
    executable: &Path,
    build_source_root: Option<&Path>,
    runner: &mut R,
) -> Result<Value, UpdateError> {
    let sync = command_invocation(UpdateStage::Sync, soda_root)?;
    crate::progress::phase("Syncing Soda");
    {
        let _span = crate::perf::span("update:sync");
        runner
            .run(&sync)
            .map_err(|detail| UpdateError::Failed(format!("sd sync failed: {detail}")))?;
    }

    let verified_root = verify_soda_checkout(soda_root)?;

    let current = installed_binary_is_current(executable, build_source_root, &verified_root);
    if current {
        crate::progress::phase("Soda is already up to date");
    } else {
        let build = command_invocation(UpdateStage::Build, &verified_root)?;
        crate::progress::phase("Building and installing Soda");
        let _span = crate::perf::span("update:install");
        runner
            .run(&build)
            .map_err(|detail| UpdateError::Failed(format!("cargo install failed: {detail}")))?;
    }

    Ok(json!({
        "repoRoot": verified_root.display().to_string(),
        "synced": true,
        "built": !current,
        "installed": !current,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        command_invocation, resolve_soda_root, run_in_soda_root, run_with_runner_from,
        CommandInvocation, UpdateError, UpdateRunner, UpdateStage,
    };
    use crate::test_support::Required;
    use serde_json::json;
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
        on_sync: Option<fn(&Path)>,
    }

    impl UpdateRunner for RecordingRunner {
        fn run(&mut self, invocation: &CommandInvocation) -> Result<(), String> {
            self.calls.push(invocation.clone());
            if invocation.stage == UpdateStage::Sync {
                if let Some(on_sync) = self.on_sync {
                    on_sync(&invocation.cwd);
                }
            }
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

        fn matching_binary() -> Self {
            let fixture = Self::new();
            let source = Path::new(env!("CARGO_MANIFEST_DIR"));
            for input in super::source::input_files(source).required("list build inputs") {
                let target = fixture.root.join(&input);
                fs::create_dir_all(target.parent().required("input parent"))
                    .required("create parent");
                fs::copy(source.join(input), target).required("copy build input");
            }
            fixture
        }

        fn installed_executable(&self) -> PathBuf {
            let bin = self.root.join(".cargo").join("bin");
            fs::create_dir_all(&bin).required("create Cargo bin directory");
            let installed = bin.join(format!("sd{}", std::env::consts::EXE_SUFFIX));
            fs::write(&installed, b"installed build").required("write installed binary");
            installed
        }

        fn outside_checkout() -> Self {
            let fixture = Self::new();
            fs::remove_dir_all(fixture.root.join(".git"))
                .required("remove outside fixture repository");
            fixture
        }

        fn write_profile_source_root(home: &Path, path: &str) {
            crate::sidecar::write_json_atomic(
                &crate::config::profile_config_path(home),
                &json!({
                    "version": 1,
                    "update": {
                        "sourceRoot": path
                    }
                }),
            )
            .required("write profile config with update.sourceRoot");
        }

        fn register(&self, home: &Path, name: &str) {
            let mut registry = crate::sidequest_registry::read_global_sidequests(home)
                .required("read fixture registry");
            let entry = serde_json::from_value(json!({
                "name": name,
                "path": home.join(".sd").join("sidequests").join(name),
                "wtName": name,
                "originWtName": "main",
                "repoRoot": self.root,
                "stream": name,
                "originStream": "default",
                "originRef": "refs/heads/main",
                "baseSha": "fixture-base",
                "state": "orphaned",
                "createdAt": "2026-11-23T18:00:00Z"
            }))
            .required("parse fixture registry entry");
            registry.sidequests.insert(name.to_owned(), entry);
            crate::sidecar::write_json_atomic(
                &crate::sidequest_registry::registry_path(home),
                &registry,
            )
            .required("write fixture registry");
        }
    }

    impl Drop for TestSodaRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).required("remove test repository directory");
        }
    }

    #[test]
    fn compiled_build_source_root_resolves_outside_checkout_and_in_non_soda_repo() {
        let home = TestSodaRepository::outside_checkout();
        let non_soda = TestSodaRepository::new();
        fs::write(
            non_soda.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write non-Soda Cargo metadata");
        let source = TestSodaRepository::new();
        let expected = source.root.canonicalize().required("canonicalize source");
        let installed = home.root.join(".cargo").join("bin").join("sd.exe");

        let mut outside_runner = RecordingRunner::default();
        let outside_result = run_with_runner_from(
            &[],
            &home.root,
            &installed,
            &home.root,
            Some(&source.root),
            &mut outside_runner,
        )
        .required("resolve compiled build source root outside checkout");
        assert_eq!(outside_result["repoRoot"], expected.display().to_string());
        assert_eq!(
            outside_runner
                .calls
                .iter()
                .map(|call| (&call.stage, &call.cwd))
                .collect::<Vec<_>>(),
            vec![
                (&UpdateStage::Sync, &expected),
                (&UpdateStage::Build, &expected)
            ]
        );

        let mut other_repo_runner = RecordingRunner::default();
        let other_repo_result = run_with_runner_from(
            &[],
            &non_soda.root,
            &installed,
            &home.root,
            Some(&source.root),
            &mut other_repo_runner,
        )
        .required("resolve compiled build source root from non-Soda repository");
        assert_eq!(
            other_repo_result["repoRoot"],
            expected.display().to_string()
        );
    }

    #[test]
    fn resolution_precedence_is_config_then_build_root_then_executable_ignoring_launch() {
        let home = TestSodaRepository::outside_checkout();
        let config_repo = TestSodaRepository::new();
        let executable_repo = TestSodaRepository::new();
        let build_repo = TestSodaRepository::new();
        let config_expected = config_repo
            .root
            .canonicalize()
            .required("canonicalize config repo");
        let executable_expected = executable_repo
            .root
            .canonicalize()
            .required("canonicalize executable repo");
        let build_expected = build_repo
            .root
            .canonicalize()
            .required("canonicalize build repo");

        TestSodaRepository::write_profile_source_root(
            &home.root,
            &config_repo.root.display().to_string(),
        );

        // 1. Configured update.sourceRoot beats build root and executable checkout.
        assert_eq!(
            resolve_soda_root(
                &executable_repo.root.join("sd.exe"),
                &home.root,
                Some(&build_repo.root),
            ),
            Ok(config_expected)
        );

        // 2. Without update.sourceRoot, build provenance beats executable checkout.
        fs::remove_file(crate::config::profile_config_path(&home.root))
            .required("remove profile config");
        assert_eq!(
            resolve_soda_root(
                &executable_repo.root.join("sd.exe"),
                &home.root,
                Some(&build_repo.root),
            ),
            Ok(build_expected)
        );

        // 3. Without config or valid build provenance, executable checkout resolves.
        let stale_build = home.root.join("moved-build-checkout");
        assert_eq!(
            resolve_soda_root(
                &executable_repo.root.join("sd.exe"),
                &home.root,
                Some(&stale_build),
            ),
            Ok(executable_expected)
        );
    }

    #[test]
    fn invalid_or_relative_configured_update_source_root_fails_loudly() {
        let home = TestSodaRepository::outside_checkout();
        let fallback_build = TestSodaRepository::new();
        let non_soda = TestSodaRepository::new();
        fs::write(
            non_soda.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write non-Soda Cargo metadata");

        // Missing configured path must fail loudly rather than falling back to build root.
        let missing = home.root.join("does-not-exist");
        TestSodaRepository::write_profile_source_root(&home.root, &missing.display().to_string());
        let missing_err = resolve_soda_root(
            &fallback_build.root.join("sd.exe"),
            &home.root,
            Some(&fallback_build.root),
        );
        assert!(
            matches!(
                missing_err,
                Err(UpdateError::Failed(ref message))
                    if message.contains("configured update.sourceRoot")
                        && message.contains("sd config unset -p update.sourceRoot")
            ),
            "expected loud failure for missing update.sourceRoot, got {missing_err:?}"
        );

        // Non-Soda configured repo must fail loudly.
        TestSodaRepository::write_profile_source_root(
            &home.root,
            &non_soda.root.display().to_string(),
        );
        let non_soda_err = resolve_soda_root(
            &fallback_build.root.join("sd.exe"),
            &home.root,
            Some(&fallback_build.root),
        );
        assert!(
            matches!(
                non_soda_err,
                Err(UpdateError::Failed(ref message))
                    if message.contains("configured update.sourceRoot")
                        && message.contains("package name")
            ),
            "expected loud failure for non-Soda update.sourceRoot, got {non_soda_err:?}"
        );

        // Relative configured path must fail loudly.
        TestSodaRepository::write_profile_source_root(&home.root, "relative/soda");
        let relative_err = resolve_soda_root(
            &fallback_build.root.join("sd.exe"),
            &home.root,
            Some(&fallback_build.root),
        );
        assert!(
            matches!(
                relative_err,
                Err(UpdateError::Failed(ref message))
                    if message.contains("configured update.sourceRoot")
                        && message.contains("must be an absolute path")
            ),
            "expected loud failure for relative update.sourceRoot, got {relative_err:?}"
        );
    }

    #[test]
    fn corrupt_or_unsupported_profile_config_is_reported() {
        let home = TestSodaRepository::outside_checkout();
        let config_path = crate::config::profile_config_path(&home.root);
        crate::sidecar::write_json_atomic(&config_path, &json!({"version": 99}))
            .required("write future profile config");

        let result = resolve_soda_root(&home.root.join("sd.exe"), &home.root, None);

        assert!(
            matches!(
                result,
                Err(UpdateError::Failed(ref message)) if message.contains("99")
            ),
            "expected unsupported profile config error, got {result:?}"
        );
    }

    #[test]
    fn stale_build_source_root_is_skipped_cleanly() {
        let home = TestSodaRepository::outside_checkout();
        let stale = home.root.join("moved-or-deleted-soda");

        let result = resolve_soda_root(
            &home.root.join(".cargo").join("bin").join("sd.exe"),
            &home.root,
            Some(&stale),
        );

        assert!(
            matches!(
                result,
                Err(UpdateError::Failed(ref message))
                    if message.contains("sd update requires a Soda source checkout")
                        && message.contains("sd config set -p update.sourceRoot <path>")
            ),
            "expected clean fallback failure for stale build root, got {result:?}"
        );
    }

    #[test]
    fn sync_precedes_build_in_the_soda_repository() {
        let repo = TestSodaRepository::new();
        let root = repo.root.canonicalize().required("canonicalize repo root");
        let mut runner = RecordingRunner::default();

        let (result, phases) = crate::progress::capture("update", || {
            run_in_soda_root(&root, &repo.installed_executable(), None, &mut runner)
        });
        result.required("run sync and build in valid Soda checkout");

        assert_eq!(
            runner
                .calls
                .iter()
                .map(|call| call.stage)
                .collect::<Vec<_>>(),
            vec![UpdateStage::Sync, UpdateStage::Build]
        );
        assert!(runner.calls.iter().all(|call| call.cwd == root));
        assert_eq!(phases, ["Syncing Soda", "Building and installing Soda"]);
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

        let result = run_with_runner_from(
            &[],
            &nested,
            &repository.root.join("sd.exe"),
            &repository.root,
            None,
            &mut runner,
        )
        .required("run update sequence");

        assert_eq!(result["repoRoot"], expected.display().to_string());
        assert_eq!(result["synced"], true);
        assert_eq!(result["built"], true);
        assert_eq!(result["installed"], true);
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

        let result = resolve_soda_root(&worktree.join("sd.exe"), &outside, None);

        fs::remove_dir_all(&outside).required("remove launch directory outside checkout");
        assert_eq!(result, Ok(expected));
    }

    #[test]
    fn does_not_fall_back_to_launch_directory_after_a_non_soda_executable_repository() {
        let non_soda = TestSodaRepository::new();
        fs::write(
            non_soda.root.join("Cargo.toml"),
            "[package]\nname = \"other\"\n",
        )
        .required("write non-Soda Cargo metadata");
        let soda = TestSodaRepository::new();
        let nested = soda.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &nested,
            &non_soda.root.join("sd.exe"),
            &soda.root,
            None,
            &mut runner,
        );
        let non_soda_root = non_soda
            .root
            .canonicalize()
            .required("canonicalize non-Soda root");

        assert_eq!(
            result,
            Err(UpdateError::Failed(format!(
                "sd update must run in the Soda repository; package name at {} is other",
                non_soda_root.display()
            )))
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn missing_soda_manifest_requires_a_source_checkout() {
        let repository = TestSodaRepository::new();
        fs::remove_file(repository.root.join("Cargo.toml")).required("remove manifest");
        let nested = repository.root.join("nested");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &nested,
            &repository.root.join("sd.exe"),
            &repository.root,
            None,
            &mut runner,
        );

        assert_eq!(
            result,
            Err(UpdateError::Failed(
                "sd update requires a Soda source checkout; no valid Soda source checkout was found from update.sourceRoot, build provenance, or the native executable; configure one with `sd config set -p update.sourceRoot <path>`".to_owned()
            ))
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn rejects_any_cli_arguments_including_long_flags() {
        let home = TestSodaRepository::outside_checkout();
        let source = TestSodaRepository::new();
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &["--from".to_owned(), source.root.display().to_string()],
            &home.root,
            &home.root.join("sd.exe"),
            &home.root,
            Some(&source.root),
            &mut runner,
        );

        assert_eq!(
            result,
            Err(UpdateError::Invalid("usage: sd update [-n]".to_owned()))
        );
        assert!(runner.calls.is_empty());
    }

    #[test]
    fn preview_reports_whether_the_binary_is_current_and_runs_nothing() {
        let repository = TestSodaRepository::matching_binary();
        let root = repository
            .root
            .canonicalize()
            .required("canonicalize source");
        let executable = repository.installed_executable();
        for current in [true, false] {
            if !current {
                fs::write(root.join("src/main.rs"), "fn main() {}\n").required("change source");
            }
            let mut runner = RecordingRunner::default();
            let result = run_with_runner_from(
                &["-n".to_owned()],
                &root,
                &executable,
                &root,
                Some(&root),
                &mut runner,
            )
            .required("preview update");
            assert_eq!(
                result,
                json!({
                    "repoRoot": root,
                    "dryRun": true,
                    "current": current,
                    "synced": false,
                    "built": false,
                    "installed": false,
                })
            );
            assert!(runner.calls.is_empty());
        }
    }

    #[test]
    fn current_checkout_executable_does_not_prove_sd_is_installed() {
        let repository = TestSodaRepository::matching_binary();
        let root = &repository.root;
        let release = root.join("target").join("release");
        fs::create_dir_all(&release).required("create build directory");
        let executable = release.join(format!("sd{}", std::env::consts::EXE_SUFFIX));
        fs::write(&executable, b"local build").required("write local build");
        let mut runner = RecordingRunner::default();
        let result = run_with_runner_from(&[], root, &executable, root, Some(root), &mut runner)
            .required("install from a local build");
        assert_eq!(result["installed"], true);
        assert_eq!(runner.calls[1].stage, UpdateStage::Build);
    }

    #[test]
    fn current_binary_skips_build_after_sync() {
        let repository = TestSodaRepository::matching_binary();
        let root = repository
            .root
            .canonicalize()
            .required("canonicalize source");
        let mut runner = RecordingRunner::default();
        let result = run_with_runner_from(
            &[],
            &root,
            &repository.installed_executable(),
            &root,
            Some(&root),
            &mut runner,
        )
        .required("update current binary");
        assert_eq!(
            result,
            json!({"repoRoot": root, "synced": true, "built": false, "installed": false})
        );
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].stage, UpdateStage::Sync);
    }

    #[test]
    fn same_version_source_change_during_sync_requires_install() {
        let repository = TestSodaRepository::matching_binary();
        let root = repository
            .root
            .canonicalize()
            .required("canonicalize source");
        let mut runner = RecordingRunner {
            on_sync: Some(|root| {
                fs::write(root.join("src/main.rs"), "fn main() {}\n")
                    .required("sync changed source");
            }),
            ..RecordingRunner::default()
        };
        let result = run_in_soda_root(
            &root,
            &repository.installed_executable(),
            Some(&root),
            &mut runner,
        )
        .required("update changed source");
        assert_eq!(
            result,
            json!({"repoRoot": root, "synced": true, "built": true, "installed": true})
        );
        assert_eq!(runner.calls[1].stage, UpdateStage::Build);
    }

    #[test]
    fn updates_a_native_cargo_checkout() {
        let repository = TestSodaRepository::new();
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &repository.root,
            &repository.root.join("sd.exe"),
            &repository.root,
            None,
            &mut runner,
        )
        .required("update native Cargo checkout");

        assert_eq!(result["synced"], true);
        assert_eq!(result["built"], true);
        assert_eq!(result["installed"], true);
        assert_eq!(runner.calls[1].program, OsString::from("cargo"));
        assert_eq!(
            runner.calls[1].args,
            ["install", "--path", ".", "--locked", "--bin", "sd", "--force"]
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

        let result = run_with_runner_from(
            &[],
            &nested,
            &repository.root.join("sd.exe"),
            &repository.root,
            None,
            &mut runner,
        );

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
    fn build_invocation_builds_and_installs_the_native_binary() {
        let root = Path::new("/repos/soda");
        let invocation =
            command_invocation(UpdateStage::Build, root).required("create build invocation");

        assert_eq!(invocation.program, OsString::from("cargo"));
        assert_eq!(
            invocation.args,
            ["install", "--path", ".", "--locked", "--bin", "sd", "--force"]
                .into_iter()
                .map(OsString::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(invocation.cwd, root);
    }

    #[test]
    fn sync_failure_prevents_the_build() {
        let repo = TestSodaRepository::new();
        let root = repo.root.canonicalize().required("canonicalize repo root");
        let mut runner = RecordingRunner {
            outcomes: VecDeque::from([Err("exit code 23".to_owned())]),
            ..RecordingRunner::default()
        };

        let result = run_in_soda_root(&root, &repo.installed_executable(), None, &mut runner);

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
    fn install_failure_is_returned_after_sync_succeeds() {
        let repo = TestSodaRepository::new();
        let root = repo.root.canonicalize().required("canonicalize repo root");
        let mut runner = RecordingRunner {
            outcomes: VecDeque::from([Ok(()), Err("exit code 7".to_owned())]),
            ..RecordingRunner::default()
        };

        let result = run_in_soda_root(&root, &repo.installed_executable(), None, &mut runner);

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
                "cargo install failed: exit code 7".to_owned()
            ))
        );
    }

    #[test]
    fn configured_update_source_root_resolves_outside_checkout() {
        let home = TestSodaRepository::outside_checkout();
        let source = TestSodaRepository::new();
        let expected = source.root.canonicalize().required("canonicalize source");
        crate::sidecar::write_json_atomic(
            &home.root.join(".sd").join("config.json"),
            &json!({
                "version": 1,
                "update": {
                    "sourceRoot": source.root.display().to_string()
                }
            }),
        )
        .required("write profile config with update.sourceRoot");
        let mut runner = RecordingRunner::default();

        let result = run_with_runner_from(
            &[],
            &home.root,
            &home.root.join(".cargo").join("bin").join("sd.exe"),
            &home.root,
            None,
            &mut runner,
        )
        .required("resolve configured update.sourceRoot outside checkout");

        assert_eq!(result["repoRoot"], expected.display().to_string());
        assert_eq!(
            runner
                .calls
                .iter()
                .map(|call| (&call.stage, &call.cwd))
                .collect::<Vec<_>>(),
            vec![
                (&UpdateStage::Sync, &expected),
                (&UpdateStage::Build, &expected)
            ]
        );
    }

    #[test]
    fn sidequest_registry_is_not_used_for_update_discovery() {
        let home = TestSodaRepository::outside_checkout();
        let source = TestSodaRepository::new();
        source.register(&home.root, "only-in-sidequests");

        let result = resolve_soda_root(
            &home.root.join(".cargo").join("bin").join("sd.exe"),
            &home.root,
            None,
        );

        assert!(
            matches!(
                result,
                Err(UpdateError::Failed(ref message))
                    if message.contains("sd update requires a Soda source checkout")
            ),
            "expected sidequests.json to be ignored, got {result:?}"
        );
    }

    #[test]
    fn build_script_embeds_source_root_outside_ci() {
        let embedded = option_env!("SODA_BUILD_SOURCE_ROOT");
        let is_ci = option_env!("CI").is_some_and(|value| {
            !value.is_empty() && !value.eq_ignore_ascii_case("false") && value != "0"
        });
        if is_ci {
            assert_eq!(embedded, None);
        } else {
            assert_eq!(embedded, Some(env!("CARGO_MANIFEST_DIR")));
        }
    }

    #[test]
    fn parse_cargo_package_name_handles_sections_comments_and_errors() {
        let standard = "[workspace]\nmembers = []\n\n[package] # comment\n# name = \"wrong\"\nname = \"soda-rs\" # inline\nversion = \"1.0.0\"\n";
        assert_eq!(
            super::parse_cargo_package_name(standard),
            Ok("soda-rs".to_owned())
        );
        let single_quoted = "[package]\nname = 'soda-rs'\n";
        assert_eq!(
            super::parse_cargo_package_name(single_quoted),
            Ok("soda-rs".to_owned())
        );
        let other_section = "[lib]\nname = \"soda_rs\"\n";
        assert!(super::parse_cargo_package_name(other_section).is_err());
        let malformed = "[package]\nname = \"soda-rs\" extra\n";
        assert!(super::parse_cargo_package_name(malformed).is_err());
    }

    #[test]
    fn ignores_decoy_launch_directory_even_when_it_impersonates_soda() {
        let home = TestSodaRepository::outside_checkout();
        let decoy = TestSodaRepository::new();
        let trusted_build = TestSodaRepository::new();
        let expected_build = trusted_build
            .root
            .canonicalize()
            .required("canonicalize trusted build root");
        let installed = home.root.join(".cargo").join("bin").join("sd.exe");

        // With build provenance present, a decoy soda-rs checkout in cwd must be ignored.
        let mut runner = RecordingRunner::default();
        let result = run_with_runner_from(
            &[],
            &decoy.root,
            &installed,
            &home.root,
            Some(&trusted_build.root),
            &mut runner,
        )
        .required("resolve trusted build root despite decoy cwd");
        assert_eq!(result["repoRoot"], expected_build.display().to_string());
        assert!(runner.calls.iter().all(|call| call.cwd == expected_build));

        // Without config, build provenance, or executable provenance, decoy cwd must fail loudly.
        let mut blocked_runner = RecordingRunner::default();
        let blocked = run_with_runner_from(
            &[],
            &decoy.root,
            &installed,
            &home.root,
            None,
            &mut blocked_runner,
        );
        assert!(
            matches!(
                blocked,
                Err(UpdateError::Failed(ref message))
                    if message.contains("sd update requires a Soda source checkout")
                        && message.contains("sd config set -p update.sourceRoot <path>")
            ),
            "expected decoy cwd to be rejected with config hint, got {blocked:?}"
        );
        assert!(blocked_runner.calls.is_empty());
    }

    #[test]
    fn aborts_before_build_if_sync_changes_soda_package_identity() {
        let repo = TestSodaRepository::new();
        let root = repo.root.canonicalize().required("canonicalize repo root");
        let mut runner = RecordingRunner {
            on_sync: Some(|root| {
                fs::write(
                    root.join("Cargo.toml"),
                    "[package]\nname = \"decoy\"\nversion = \"0.1.0\"\n",
                )
                .required("tamper Cargo.toml during sync");
            }),
            ..RecordingRunner::default()
        };

        let result = run_in_soda_root(&root, &repo.installed_executable(), None, &mut runner);

        assert!(
            matches!(
                result,
                Err(UpdateError::Failed(ref message)) if message.contains("decoy")
            ),
            "expected post-sync package check failure, got {result:?}"
        );
        assert_eq!(runner.calls.len(), 1);
        assert_eq!(runner.calls[0].stage, UpdateStage::Sync);
    }
}

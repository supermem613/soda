// Rebuilds this crate when another checkout reuses its target directory. See .cargo/config.toml.
#[cfg(test)]
const _: Option<&str> = option_env!("SODA_WORKSPACE_ROOT");

mod cli;
mod core;
mod git;
mod guard;
mod inspect;
mod maintenance;
mod ops;
mod pack;
mod review;
mod state;
pub mod undo;
mod workflows;

pub(crate) use self::core::command_contract;
pub(crate) use self::core::command_contract::CliCommandError;
pub use self::core::{
    config, help, journal, locks, owned_process, path_policy, progress, review_export,
    review_file_navigation, schema, sidecar, workspace_paths,
};
pub use self::git::{
    checkout_filter, checkout_form, git_compatibility, git_engine, transport_trace, worktree_cow,
};
pub(crate) use self::git::{pack_indexer, parallel, parallel_checkout};
pub use self::guard::{hook_protocol, hooks, interlock, interlock_meta};
pub use self::inspect::{annotate, describe, diff, filelog, files, history, labels, print, status};
pub use self::maintenance::{doctor, repair, report};
pub(crate) use self::maintenance::{perf, update, update_process};
pub use self::ops::{
    hook_recovery, lifecycle, merge, move_ops, recovery, remove_ops, restore, shelf_restore,
    snapshot, stream, stream_ops, unsubmit,
};
pub use self::pack::{dpk, dpk_diff, dpk_transform, shelf, shelf_manifest};
pub use self::review::{
    review_app, review_captured, review_captured_input, review_display, review_live_watch,
    review_native_session, review_providers, review_records, review_source, review_tdiff,
    review_tdiff_interactive, review_vdiff,
};
pub(crate) use self::state::transaction_markers;
pub use self::state::{
    chunks, conflicts, reconcile, resolution_cache, review_conflict_chunks, sidequest_process,
    sidequest_registry, workspace, workspace_init, workspace_ops, workspace_repair,
    workspace_store,
};
pub use self::workflows::{
    dpk_ops, dpk_sidequest, remote_sync, resolve, sidequest_fold, sidequest_lifecycle,
    sidequest_query, sidequest_start,
};
#[cfg(windows)]
pub use review_vdiff::run_native_vdiff_worker;
#[cfg(test)]
pub(crate) use soda_test_support as test_filter_fixture;

pub use git_engine::{
    rel_repo_path, repository_from_remote_url, GitErrorDetails, GitRepository, GitRepositoryError,
    GitSignature, ObjectFormat, RepositoryInfo, RepositoryState,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SCHEMA_VERSION: u8 = 2;
pub const SUCCESS_EXIT_CODE: u8 = 0;
pub const INVALID_INPUT_EXIT_CODE: u8 = 1;
pub const COMMAND_ERROR_EXIT_CODE: u8 = 1;

use std::path::Path;
use std::time::Instant;

#[cfg(test)]
pub(crate) use self::cli::run_config_command;
pub use self::cli::{
    classify, extract_global_config_overrides, output_to_stderr, Classification, CliOutput,
};
pub(crate) use self::cli::{
    render_non_interactive_at, revert_file_chunk_journaled, run_review_chunk,
};
pub(crate) use self::state::workspace_init::reconcile_auto_discovered_files;

pub fn render<I, S>(args: I) -> cli::CliOutput
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let started_at = Instant::now();
    let (args, cli_config) = match cli::preprocess_public_args_inner(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => {
            return render_rejected(
                &std::env::current_dir().unwrap_or_default(),
                &raw_args,
                &error,
                started_at,
            )
        }
    };
    let _config_guard = self::config::ScopedCliConfigGuard::new(cli_config);
    let repo_root = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            return cli::CliOutput {
                stdout: cli::error_envelope(
                    "sd",
                    &format!("soda: could not discover the current repository: {error}"),
                    Some(cli::USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            };
        }
    };
    render_preprocessed_at(repo_root, args, perf::requested(&raw_args), started_at)
}

/// Runs a command that the executable starts itself, with the same capture as every other command.
///
/// `args` starts with the command name. `run` gets the arguments after it, without the capture
/// flags.
pub fn render_captured_at(
    working_dir: &Path,
    args: &[String],
    run: impl FnOnce(&[String]) -> cli::CliOutput,
) -> cli::CliOutput {
    let command = args.first().cloned().unwrap_or_default();
    let capture = perf::Capture::start(perf::requested(args), working_dir, Instant::now());
    let mut output = run(args_without_capture_flags(args)
        .get(1..)
        .unwrap_or_default());
    if let Some(capture) = capture {
        capture.finish(working_dir, &command, &mut output);
    }
    output
}

/// Removes the capture flags before the end of options.
pub fn args_without_capture_flags(args: &[String]) -> Vec<String> {
    let end = args
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(args.len());
    let mut kept = args[..end]
        .iter()
        .filter(|argument| !perf::is_capture_flag(argument))
        .cloned()
        .collect::<Vec<_>>();
    kept.extend_from_slice(&args[end..]);
    kept
}

/// Reports arguments that stop before a command starts. `-z` still returns its report.
fn render_rejected(
    repo_root: &Path,
    raw_args: &[String],
    error: &cli::PreprocessError,
    started_at: Instant,
) -> cli::CliOutput {
    let capture = perf::requested(raw_args)
        .then(|| perf::Capture::start(true, repo_root, started_at))
        .flatten();
    let mut output = cli::preprocess_error(raw_args, error, started_at);
    if let Some(capture) = capture {
        let command = cli::command_name_from_args(raw_args).unwrap_or("sd");
        capture.finish(repo_root, command, &mut output);
    }
    output
}

pub fn render_tdiff_at<P: AsRef<Path>>(
    working_dir: P,
    args: &[String],
    stdin_text: Option<&str>,
) -> cli::CliOutput {
    let started_at = Instant::now();
    match review_tdiff::run(args, working_dir.as_ref(), stdin_text) {
        Ok(stdout) => cli::CliOutput {
            stdout,
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Err(error) => cli::CliOutput {
            stdout: cli::error_envelope(
                "tdiff",
                &error.to_string(),
                None,
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
    }
}

pub fn render_vdiff_at<P: AsRef<Path>>(
    working_dir: P,
    args: &[String],
    stdin_text: Option<&str>,
) -> cli::CliOutput {
    let started_at = Instant::now();
    match review_vdiff::run(args, working_dir.as_ref(), stdin_text) {
        Ok(data) => cli::CliOutput {
            stdout: cli::success_envelope("vdiff", &data, started_at.elapsed().as_millis()),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Err(error) => cli::CliOutput {
            stdout: cli::error_envelope(
                "vdiff",
                &error.to_string(),
                None,
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
    }
}

pub fn render_at<P, I, S>(repo_root: P, args: I) -> cli::CliOutput
where
    P: AsRef<Path>,
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let started_at = Instant::now();
    let (args, cli_config) = match cli::preprocess_public_args_inner(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => return render_rejected(repo_root.as_ref(), &raw_args, &error, started_at),
    };
    let _config_guard = self::config::ScopedCliConfigGuard::new(cli_config);
    render_preprocessed_at(repo_root, args, perf::requested(&raw_args), started_at)
}

/// Runs the CLI command in-process against `repo_root` with a thread-local home directory.
/// Any `-g profile.home=<dir>` flag in `args` overrides `home_dir` only for this thread, never the global slot.
pub fn render_at_with_home<P, H, I, S>(repo_root: P, home_dir: H, args: I) -> cli::CliOutput
where
    P: AsRef<Path>,
    H: AsRef<Path>,
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let started_at = Instant::now();
    let (args, mut cli_config) = match cli::preprocess_public_args_inner(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => return render_rejected(repo_root.as_ref(), &raw_args, &error, started_at),
    };
    if cli_config.explicit_home.is_none() {
        cli_config.explicit_home = Some(home_dir.as_ref().to_path_buf());
    }
    let _config_guard = self::config::ScopedCliConfigGuard::new(cli_config);
    render_preprocessed_at(repo_root, args, perf::requested(&raw_args), started_at)
}

fn render_preprocessed_at<P: AsRef<Path>>(
    repo_root: P,
    args: Vec<String>,
    capture_requested: bool,
    started_at: Instant,
) -> cli::CliOutput {
    let repo_root = repo_root.as_ref();
    let command = args.first().cloned().unwrap_or_default();
    // Global options such as `-V` have a frozen output contract and no work to time.
    let capture = if command.starts_with('-') {
        None
    } else {
        perf::Capture::start(capture_requested, repo_root, started_at)
    };
    let mut output = render_command_at(repo_root, args, started_at);
    if let Some(capture) = capture {
        capture.finish(repo_root, &command, &mut output);
    }
    output
}

fn render_command_at(repo_root: &Path, args: Vec<String>, started_at: Instant) -> cli::CliOutput {
    if let Some(help_or_error) = cli::preflight_public_command(&args, started_at) {
        return help_or_error;
    }
    if let Some(output) = cli::refuse_format_mismatch(repo_root, &args, started_at) {
        return output;
    }
    if args.first().is_some_and(|command| command == "vdiff") {
        return render_vdiff_at(repo_root, &args[1..], None);
    }
    if args.first().is_some_and(|command| command == "tdiff") {
        return render_tdiff_at(repo_root, &args[1..], None);
    }
    cli::render_non_interactive_body(repo_root, args, started_at)
}

pub fn render_with_progress(args: Vec<String>) -> cli::CliOutput {
    let command = cli::progress_command(&args);
    progress::terminal(&command, || render(args))
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::fmt::Debug;

    pub trait Required<T> {
        fn required(self, message: &str) -> T;
    }

    impl<T, E: Debug> Required<T> for Result<T, E> {
        fn required(self, message: &str) -> T {
            match self {
                Ok(value) => value,
                Err(error) => panic!("{message}: {error:?}"),
            }
        }
    }

    impl<T> Required<T> for Option<T> {
        fn required(self, message: &str) -> T {
            match self {
                Some(value) => value,
                None => panic!("{message}"),
            }
        }
    }

    pub trait RequiredErr<E> {
        fn required_err(self, message: &str) -> E;
    }

    impl<T: Debug, E> RequiredErr<E> for Result<T, E> {
        fn required_err(self, message: &str) -> E {
            match self {
                Ok(value) => panic!("{message}: unexpected Ok({value:?})"),
                Err(error) => error,
            }
        }
    }
}

#[cfg(test)]
#[test]
fn interlock_meta_round_trip() {
    use crate::interlock_meta::{read_interlock_meta, write_interlock_meta, InterlockMetadata};
    use crate::test_support::Required;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = PathBuf::from("target")
        .join("interlock-meta-tests")
        .join(format!("round-trip-{counter}"));
    let path = root.join("git-hooks-meta.json");
    let metadata = InterlockMetadata {
        version: 1,
        prior_hooks_path: "custom-hooks".to_owned(),
        resolved_managed_path: PathBuf::from(r"C:\workspace\.sd\git-hooks"),
        repository_root: PathBuf::from(r"C:\workspace"),
        scope: "local".to_owned(),
        generation: 7,
        captured_at: "2026-09-22T18:30:40.164Z".to_owned(),
        current_config: r"C:\workspace\.sd\git-hooks".to_owned(),
        restoration_token: "restore-token-7".to_owned(),
    };

    write_interlock_meta(&path, &metadata).required("write interlock metadata");
    let restored = read_interlock_meta(&path).required("read interlock metadata");

    assert_eq!(restored, metadata);
    let json = std::fs::read_to_string(&path).required("read metadata JSON");
    assert!(json.contains("\"version\""));
    assert!(json.contains("\"priorHooksPath\""));
    assert!(json.contains("\"resolvedHooksPath\""));
    assert!(json.contains("\"currentConfig\""));
    assert!(json.contains("\"repositoryRoot\""));
    assert!(json.contains("\"capturedAt\""));
    assert!(json.contains("\"restorationToken\""));

    std::fs::remove_dir_all(root).required("remove metadata test directory");
}

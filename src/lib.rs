pub mod annotate;
pub mod checkout_filter;
pub mod checkout_form;
pub mod chunks;
mod command_contract;
pub mod config;
pub mod conflicts;
pub mod describe;
pub mod diff;
pub mod doctor;
pub mod dpk;
pub mod dpk_diff;
pub mod dpk_ops;
pub mod dpk_sidequest;
pub mod dpk_transform;
pub mod filelog;
pub mod files;
pub mod git_compatibility;
pub mod git_engine;
pub mod help;
pub mod history;
pub mod hook_protocol;
pub mod hook_recovery;
pub mod hooks;
pub mod interlock;
pub mod interlock_meta;
pub mod journal;
pub mod labels;
pub mod lifecycle;
pub mod locks;
pub mod merge;
pub mod move_ops;
pub mod owned_process;
mod pack_indexer;
mod parallel_checkout;
pub mod path_policy;
pub mod print;
pub mod progress;
pub mod reconcile;
pub mod recovery;
pub mod remote_sync;
pub mod repair;
pub mod report;
pub mod resolution_cache;
pub mod resolve;
pub mod restore;
pub mod review_app;
pub mod review_captured;
pub mod review_captured_input;
pub mod review_conflict_chunks;
pub mod review_display;
pub mod review_export;
pub mod review_file_navigation;
pub mod review_live_watch;
pub mod review_native_session;
pub mod review_providers;
pub mod review_records;
pub mod review_source;
pub mod review_tdiff;
pub mod review_tdiff_interactive;
pub mod review_vdiff;
#[cfg(windows)]
pub use review_vdiff::run_native_vdiff_worker;
pub mod schema;
pub mod shelf;
pub mod shelf_manifest;
pub mod shelf_restore;
pub mod sidecar;
pub mod sidequest_fold;
pub mod sidequest_lifecycle;
pub mod sidequest_process;
pub mod sidequest_query;
pub mod sidequest_registry;
pub mod sidequest_start;
pub mod snapshot;
pub mod status;
pub mod stream;
pub mod stream_ops;
pub mod transport_trace;
pub mod undo;
pub mod unsubmit;
mod update;
mod update_process;
pub mod workspace;
pub mod workspace_init;
pub mod workspace_ops;
pub mod workspace_paths;
pub mod workspace_repair;
pub mod workspace_store;
pub mod worktree_cow;

#[cfg(test)]
#[path = "../tests/support/filter_fixture.rs"]
pub(crate) mod test_filter_fixture;

#[cfg(test)]
#[test]
fn inspect_git_interlock_reports_healthy_managed_hooks() {
    crate::interlock::tests::inspect_git_interlock_reports_healthy_managed_hooks();
}

#[cfg(test)]
#[test]
fn inspect_git_interlock_reports_and_repairs_drift() {
    crate::interlock::tests::inspect_git_interlock_reports_and_repairs_drift();
}

#[cfg(test)]
#[test]
fn developer_git_interlock_bypass_is_explicit_and_reversible() {
    crate::interlock::tests::developer_git_interlock_bypass_is_explicit_and_reversible();
}

#[cfg(test)]
#[test]
fn lifecycle_interlock_install_and_uninit_restores_prior_hooks_path() {
    crate::lifecycle::tests::lifecycle_interlock_install_and_uninit_restores_prior_hooks_path();
}

#[cfg(test)]
#[test]
fn hooks_status_reports_managed_state() {
    crate::hooks::tests::hooks_status_reports_managed_state();
}

#[cfg(test)]
#[test]
fn hooks_status_reports_contention_until_next_workspace_command() {
    crate::hooks::tests::hooks_status_reports_contention_until_next_workspace_command();
}

#[cfg(test)]
#[test]
fn dev_perf_toggle_uses_json_marker() {
    crate::hooks::tests::dev_perf_toggle_uses_json_marker();
}

#[cfg(test)]
#[test]
fn schema_summary_lists_catalog_paths() {
    crate::schema::tests::schema_summary_lists_catalog_paths();
}

#[cfg(test)]
#[test]
fn schema_path_filter_returns_matching_commands() {
    crate::schema::tests::schema_path_filter_returns_matching_commands();
}

#[cfg(test)]
#[test]
fn schema_unknown_flag_is_invalid() {
    crate::schema::tests::schema_unknown_flag_is_invalid();
}

#[cfg(test)]
#[test]
fn config_service_contract() {
    crate::config::tests::config_service_contract();
}

#[cfg(test)]
#[test]
fn config_cli_contract() {
    crate::config::tests::config_cli_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_contract() {
    crate::config::tests::repo_defaults_contract_tests::repo_defaults_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_set_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::repo_defaults_set_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_invalid_key_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::repo_defaults_invalid_key_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_set_usage_envelope_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_set_usage_envelope_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_unset_usage_envelope_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_unset_usage_envelope_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_remove_usage_envelope_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_remove_usage_envelope_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_empty_match_error_envelope_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_empty_match_error_envelope_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_empty_value_error_envelope_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_empty_value_error_envelope_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_unset_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::repo_defaults_unset_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_unset_removes_empty_entry_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_unset_removes_empty_entry_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_remove_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::repo_defaults_remove_contract();
}

#[cfg(test)]
#[test]
fn repo_defaults_remove_drops_empty_array_contract() {
    crate::config::tests::repo_defaults_crud_contract_tests::
        repo_defaults_remove_drops_empty_array_contract();
}

pub use git_engine::{
    rel_repo_path, repository_from_remote_url, GitErrorDetails, GitRepository, GitRepositoryError,
    GitSignature, ObjectFormat, RepositoryInfo, RepositoryState,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const SCHEMA_VERSION: u8 = 2;
pub const SUCCESS_EXIT_CODE: u8 = 0;
pub const INVALID_INPUT_EXIT_CODE: u8 = 1;
pub const COMMAND_ERROR_EXIT_CODE: u8 = 1;

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::chunks::ChunkView;
use crate::dpk::DpkAction;
use crate::journal::{
    append_record, JournalLifecycleHook, JournalRecord, JournalStatus, RecoveryMetadata,
    UndoMetadata,
};
use crate::restore::{restore_history_transaction_with_options, SnapshotRestoreInput};
use crate::shelf::{ShelfAction, ShelfArchive, ShelfFileRecord, ShelfFileType, ShelfMetadata};
use crate::shelf_manifest::ShelfManifestEntry;
use crate::sidecar::{OpenedFile, PendingState};
use crate::snapshot::{
    assert_snapshot_ownership_supported, capture_snapshot, capture_snapshot_scoped,
    read_scoped_sidequests, SnapshotCaptureInput,
};
use crate::undo::{
    begin_history_restore_with_drift, history_restore_journal_path, prepare_history_restore,
    read_history, read_snapshot_manifest, read_undo_retention,
    record_successful_mutation_with_retention, recover_history_restore,
    recover_redo_retaining_stashes_with_lock, redo_retention_journal_path, snapshot_path,
    validate_event_id, HistoryDirection, SnapshotLabel, UndoOperation, UndoSnapshotRef, UndoStatus,
};
use crate::workspace::{
    classify_workspace_file, find_opened_file, normalize_workspace_path,
    normalize_workspace_path_preserving_case, validate_changelist_name, WorkspaceFileType,
    DEFAULT_CHANGELIST,
};
use crate::workspace_init::{cli_workspace, read_repo_meta, WorkspaceContext};
use crate::workspace_ops::{ChunkAssignmentRequest, WorkspaceOpError};
use crate::workspace_paths::WorkspacePaths;
use crate::workspace_store::WorkspaceStoreError;
use git2::{Repository, Status, StatusOptions};
use uuid::Uuid;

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

const _LEGACY_HELP_TEXT: &str = "\
sd v0.1.0 (soda-rs)

Usage: sd <command> [options]

Options:
  -h, --help  Show this help text
  -V          Show the version

Commands:
  change <name>                         Create a named changelist
  reword -c <changelist> -d <description>
                                         Update a pending changelist description
  revert [-f] [-a] [-c <changelist>] <path-or-change>...
                                         Revert opened files or a submitted change
  undo <eventId> [-n]                     Undo a specific operation by event ID
  redo <eventId> [-n]                     Redo a specific operation by event ID
  submit [-c <changelist>] [-d <description>]
                                         Submit opened add/edit files
  unsubmit                               Move the unpublished branch tip back and reopen its changes
  assign -c <changelist> <path>         Move an opened file to a changelist
  annotate <path>                       Read native HEAD line attribution
  chunk -c <changelist> <file>:<start>-<end>
                                         Assign changed chunks to a changelist
  chunk -d <file>:<start>-<end>         Return changed chunks to default
  chunks [<path>]                       Read changed chunk ownership
  conflicts                             Read native whole-file conflicts
  resolve <file> -u|-i|-b               Resolve one native index conflict
  merge <stream> [-f]                   Merge a local named stream
  merge continue                        Finalize a resolved stream merge
  merge abort                           Abort and restore a stream merge
  describe <cl>                         Read native commit summary
  diff [-p <file.dpk>]                 Read the native worktree or DPK diff
  pack [<changelist>] [-o <file.dpk>]    Write a portable DPK archive
  apply <file.dpk> [-f] [-c <cl>] [-n]    Apply a DPK archive
  materialize <path> [-c <cl>]            Read base and post images
  filelog <path>                        Read native file revision history
  files <pattern>[@<rev>]...            Read tracked file paths at a revision
  history                              Read native submitted commit history
  label <name>                          Create, annotate, or delete a label
  labels [pattern]                      Read native git tag names matching pattern
  opened [-c <changelist>] [-a]         Read opened files
  print [-q] <path>[@<rev>]...          Read tracked file contents at a revision
  reopen -c <changelist> <path>         Move an opened file to a changelist
  shelf save [cl]                       Save a pending changelist as a shelf
  shelf list                            List saved shelves
  shelf show [id]                       Show a saved shelf
  shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f]
                                         Restore a saved shelf
  shelf delete <id>                     Delete a saved shelf
  init [path]                           Initialize or adopt a repository workspace
  connect [repository-or-url]           Connect a repository to Soda
  clone <repository-or-url> [destination]
                                         Clone a repository and initialize Soda
  uninit                                Remove this repository's .sd workspace
  status                                 Read repository and workspace status
  hooks status                          Report live managed-hooks state
  dev git-interlock disable -d <reason> Disable raw git interlock hooks locally
  dev git-interlock enable              Enable raw git interlock hooks locally
  dev git-interlock status              Report local git interlock bypass state
  dev perf <on|off|status>              Toggle or report the sticky perf marker
  stream [list]                          List named streams
  stream create <name>                   Create and enter a detached named stream
  stream switch <name>                   Switch between the default and named streams
  stream delete <name>                   Delete a named stream
  stream bind <remote>/<branch>          Bind the current stream to a remote branch
  stream unbind                           Clear or restore the current stream binding
  stream compact [-n] [-d <text>] [-b <rev>] [-t <bytes>]
                                         Collapse unpushed history onto a verified base
  pull [-r <remote>] [-n] [-f] [-e] [<branch>]
                                         Reconcile the current stream from a remote
  push [-r <remote>] [-n] [-t <target>] [<branch>]
                                         Publish the current stream to a remote
  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream
  update                                 Run `sd sync`, then build Soda
  config [list|get|set|unset|path|migrate] Manage soda configuration
  schema [path...] [-s]                 Emit the machine-readable command catalog
  doctor [fix]                          Check repository health
  report <create|inspect>               Create or inspect a diagnostic bundle
  recovery [scan|export|import|fix]     Inspect or repair stale checkout state
  repair [-n] [-p]                      Repair the default stream from upstream
  sidequest <verb> [name]               Manage sidequest worktrees
  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision
  clean [-n] [-x]                         Archive and remove untracked files
";
const VERSION_TEXT: &str = concat!("sd v", env!("CARGO_PKG_VERSION"), "\n");
const USAGE_HINT: &str = "Run 'sd help' for usage.";
const PUBLIC_FLAG_HINT: &str = "Matrix v5: no --name and no multi-character -word public flags.";

#[derive(Debug, Eq, PartialEq)]
pub enum Classification {
    Help,
    Version,
    MissingCommand,
    UnsupportedCommand(String),
}

#[derive(Debug, Eq, PartialEq)]
pub struct CliOutput {
    pub stdout: String,
    /// Supplemental diagnostics that do not replace stdout or the command exit status.
    pub stderr: String,
    pub exit_code: u8,
}

pub fn classify<I, S>(args: I) -> Classification
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    match args.as_slice() {
        [] => Classification::MissingCommand,
        [arg] if arg == "-h" => Classification::Help,
        [arg] if arg == "-V" => Classification::Version,
        [arg, ..] => Classification::UnsupportedCommand(arg.clone()),
    }
}

pub fn output_to_stderr(args: &[String]) -> bool {
    let Ok((args, _)) = preprocess_public_args_inner(args) else {
        return false;
    };
    if args.is_empty()
        || args
            .first()
            .is_some_and(|arg| matches!(arg.as_str(), "-h" | "help"))
    {
        return true;
    }
    let help_requested = args
        .iter()
        .take_while(|arg| arg.as_str() != "--")
        .any(|arg| arg == "-h");
    help_requested
}

pub fn render<I, S>(args: I) -> CliOutput
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let raw_args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let started_at = Instant::now();
    let args = match preprocess_public_args(&raw_args) {
        Ok(args) => args,
        Err(error) => return public_flag_error(&raw_args, &error, started_at),
    };
    let repo_root = match std::env::current_dir() {
        Ok(path) => path,
        Err(error) => {
            return CliOutput {
                stdout: error_envelope(
                    "sd",
                    &format!("soda: could not discover the current repository: {error}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            };
        }
    };
    render_preprocessed_at(repo_root, args, started_at)
}

pub fn render_tdiff_at<P: AsRef<Path>>(
    working_dir: P,
    args: &[String],
    stdin_text: Option<&str>,
) -> CliOutput {
    let started_at = Instant::now();
    match review_tdiff::run(args, working_dir.as_ref(), stdin_text) {
        Ok(stdout) => CliOutput {
            stdout,
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Err(error) => CliOutput {
            stdout: error_envelope(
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
) -> CliOutput {
    let started_at = Instant::now();
    match review_vdiff::run(args, working_dir.as_ref(), stdin_text) {
        Ok(data) => CliOutput {
            stdout: success_envelope("vdiff", &data, started_at.elapsed().as_millis()),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Err(error) => CliOutput {
            stdout: error_envelope(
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

pub fn render_at<P, I, S>(repo_root: P, args: I) -> CliOutput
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
    let args = match preprocess_public_args(&raw_args) {
        Ok(args) => args,
        Err(error) => return public_flag_error(&raw_args, &error, started_at),
    };
    render_preprocessed_at(repo_root, args, started_at)
}

/// Runs the CLI command in-process against `repo_root` with a thread-local home directory.
/// Any `--home <dir>` flag in `args` overrides `home_dir` only for this thread, never the global slot.
pub fn render_at_with_home<P, H, I, S>(repo_root: P, home_dir: H, args: I) -> CliOutput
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
    let (args, explicit_home) = match preprocess_public_args_inner(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => return public_flag_error(&raw_args, &error, started_at),
    };
    let effective_home = explicit_home.unwrap_or_else(|| home_dir.as_ref().to_path_buf());
    let _home_guard = crate::config::ScopedHomeDirGuard::new(effective_home);
    render_preprocessed_at(repo_root, args, started_at)
}

fn render_preprocessed_at<P: AsRef<Path>>(
    repo_root: P,
    args: Vec<String>,
    started_at: Instant,
) -> CliOutput {
    if let Some(command) = args.first() {
        let global_text_command = matches!(command.as_str(), "-h" | "-V");
        if !global_text_command && !is_public_dispatch_command(command) {
            let help_requested = args
                .iter()
                .take_while(|arg| arg.as_str() != "--")
                .any(|arg| arg == "-h");
            if help_requested {
                return CliOutput {
                    stdout: crate::help::render_top_level()
                        .unwrap_or_else(|error| format!("soda: internal error: {error}\n")),
                    stderr: String::new(),
                    exit_code: SUCCESS_EXIT_CODE,
                };
            }
            return unknown_command_output(command, started_at);
        }
    }
    if let Some(help) = crate::command_contract::render_help(&args) {
        return CliOutput {
            stdout: help.to_owned(),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        };
    }
    if let Err(error) = crate::command_contract::validate(&args) {
        return CliOutput {
            stdout: commander_error_envelope(
                &error.command,
                &error.message,
                error.missing_parameter.as_deref(),
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: INVALID_INPUT_EXIT_CODE,
        };
    }
    if args.first().is_some_and(|command| command == "vdiff") {
        return render_vdiff_at(repo_root.as_ref(), &args[1..], None);
    }
    if args.first().is_some_and(|command| command == "tdiff") {
        return render_tdiff_at(repo_root.as_ref(), &args[1..], None);
    }
    if args
        .first()
        .is_some_and(|command| matches!(command.as_str(), "submit" | "revert"))
    {
        let allow_resolved_text_revert = args
            .first()
            .is_some_and(|command| matches!(command.as_str(), "submit" | "revert"));
        if let Err(error) = reject_native_typed_ownership_before_context(
            repo_root.as_ref(),
            allow_resolved_text_revert,
        ) {
            let command = args.first().map_or("", String::as_str);
            let message = match error {
                CliCommandError::Invalid(message) => message,
                CliCommandError::Failed(message) => message,
                CliCommandError::FailedWithHint { error, hint: _ }
                | CliCommandError::FailedWithDetail { error, .. } => error,
            };
            return CliOutput {
                stdout: error_envelope(
                    command,
                    &format!("soda: {message}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            };
        }
    }
    if lifecycle_requires_typed_ownership_guard(&args) {
        if let Err(error) =
            crate::snapshot::assert_native_ownership_before_context(repo_root.as_ref())
        {
            let command = args.first().map_or("", String::as_str);
            return CliOutput {
                stdout: error_envelope(
                    command,
                    &format!("soda: {error}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            };
        }
        if let Err(error) = reject_history_target_typed_ownership(repo_root.as_ref(), &args) {
            let command = args.first().map_or("", String::as_str);
            let message = match error {
                CliCommandError::Invalid(message) => message,
                CliCommandError::Failed(message) => message,
                CliCommandError::FailedWithHint { error, hint: _ }
                | CliCommandError::FailedWithDetail { error, .. } => error,
            };
            return CliOutput {
                stdout: error_envelope(
                    command,
                    &format!("soda: {message}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            };
        }
    }
    let staging_read_only = match staging_is_read_only(&args) {
        Ok(read_only) => read_only,
        Err(error) => {
            return staged_index_error_output(
                args.first().map_or("", String::as_str),
                &error,
                started_at,
            );
        }
    };
    let staging_managed = manages_staged_index(&args, staging_read_only);
    let (staging_message, discovered_repository) = if staging_managed {
        match prepare_staged_index(repo_root.as_ref(), &args, staging_read_only) {
            Ok((message, repository)) => (message, repository),
            Err(error) if staging_read_only => (
                Some(format!(
                    "warning: could not inspect staged index content: {error}"
                )),
                None,
            ),
            Err(error) => {
                return staged_index_error_output(
                    args.first().map_or("", String::as_str),
                    &error,
                    started_at,
                );
            }
        }
    } else {
        (None, None)
    };
    let mut hook_journal = Vec::new();
    let mut start_diagnostics = Vec::new();
    let mut runtime_journal = if args.first().is_some_and(|command| {
        is_workspace_command(command) && !matches!(command.as_str(), "journal" | "uninit")
    }) {
        RuntimeJournalCapture::start_with_repository(
            repo_root.as_ref(),
            discovered_repository.as_ref(),
            &args,
            started_at,
            &mut start_diagnostics,
        )
    } else {
        None
    };
    drop(discovered_repository);
    let mut output = (|| -> CliOutput {
        match args.as_slice() {
            [] => CliOutput {
                stdout: format!(
                    "sd v{VERSION} (soda)\n\n{}",
                    crate::help::render_top_level()
                        .unwrap_or_else(|error| format!("soda: internal error: {error}\n"))
                ),
                stderr: String::new(),
                exit_code: INVALID_INPUT_EXIT_CODE,
            },
            [arg] if arg == "-h" => CliOutput {
                stdout: crate::help::render_top_level()
                    .unwrap_or_else(|error| format!("soda: internal error: {error}\n")),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            },
            [arg] if arg == "-V" => CliOutput {
                stdout: VERSION_TEXT.to_owned(),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            },
            [command] if command == "help" => CliOutput {
                stdout: crate::help::render_top_level()
                    .unwrap_or_else(|error| format!("soda: internal error: {error}\n")),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            },
            [command, topic] if command == "help" => match crate::help::render_command(topic) {
                Ok(stdout) => CliOutput {
                    stdout,
                    stderr: String::new(),
                    exit_code: SUCCESS_EXIT_CODE,
                },
                Err(_) => CliOutput {
                    stdout: format!("unknown topic: {topic}\n"),
                    stderr: String::new(),
                    exit_code: INVALID_INPUT_EXIT_CODE,
                },
            },
            [command, arg] if arg == "-h" => match crate::help::render_command_usage(command) {
                Ok(stdout) => CliOutput {
                    stdout,
                    stderr: String::new(),
                    exit_code: SUCCESS_EXIT_CODE,
                },
                Err(_) => CliOutput {
                    stdout: usage_error_envelope(
                        command,
                        &format!("soda: unknown command '{command}'"),
                        USAGE_HINT,
                        &format!("sd schema {command}"),
                        started_at.elapsed().as_millis(),
                    ),
                    stderr: String::new(),
                    exit_code: INVALID_INPUT_EXIT_CODE,
                },
            },
            [command, rest @ ..] if command == "schema" => {
                match crate::schema::run(rest, VERSION, started_at.elapsed().as_millis()) {
                    Ok(stdout) => CliOutput {
                        stdout,
                        stderr: String::new(),
                        exit_code: SUCCESS_EXIT_CODE,
                    },
                    Err(crate::schema::SchemaError::Invalid(message)) => CliOutput {
                        stdout: error_envelope(
                            "schema",
                            &format!("soda: {message}"),
                            Some(USAGE_HINT),
                            started_at.elapsed().as_millis(),
                        ),
                        stderr: String::new(),
                        exit_code: INVALID_INPUT_EXIT_CODE,
                    },
                }
            }
            [command, rest @ ..] if command == "config" => {
                run_config_command(rest, repo_root.as_ref(), started_at)
            }
            [command, rest @ ..] if command == "doctor" => {
                run_doctor_command(rest, repo_root.as_ref(), started_at)
            }
            [command, rest @ ..] if command == "sidequest" => {
                run_sidequest_command(rest, repo_root.as_ref(), started_at)
            }
            [command, rest @ ..] if is_workspace_command(command) => {
                let lifecycle = match prepare_lifecycle_dispatch(command, rest, repo_root.as_ref())
                {
                    Ok(lifecycle) => lifecycle,
                    Err(error) => {
                        return CliOutput {
                            stdout: error_envelope(
                                command,
                                &format!("soda: {error}"),
                                Some(USAGE_HINT),
                                started_at.elapsed().as_millis(),
                            ),
                            stderr: String::new(),
                            exit_code: COMMAND_ERROR_EXIT_CODE,
                        }
                    }
                };
                let dispatch_args = lifecycle
                    .as_ref()
                    .map(|dispatch| dispatch.dispatch_args.as_slice())
                    .unwrap_or(rest);
                let response_command =
                    match (command.as_str(), dispatch_args.first().map(String::as_str)) {
                        ("shelf", Some("save")) => "shelf save",
                        ("shelf", Some("list")) => "shelf list",
                        ("shelf", Some("show")) => "shelf show",
                        ("shelf", Some("restore")) => "shelf restore",
                        ("shelf", Some("delete")) => "shelf delete",
                        _ => command,
                    };
                match run_workspace_command(
                    command,
                    dispatch_args,
                    repo_root.as_ref(),
                    runtime_journal
                        .as_ref()
                        .map(|capture| capture.event_id.as_str()),
                    &mut hook_journal,
                ) {
                    Ok(data) => {
                        let after_head = lifecycle
                            .as_ref()
                            .and_then(|_| read_repository_head(repo_root.as_ref()));
                        match attach_lifecycle_hook(
                            command,
                            &data,
                            lifecycle.as_ref(),
                            after_head.as_deref(),
                            repo_root.as_ref(),
                            &mut hook_journal,
                        ) {
                            Ok((data, hook)) => CliOutput {
                                stdout: success_envelope_with_hook(
                                    response_command,
                                    &data,
                                    started_at.elapsed().as_millis(),
                                    hook.as_ref(),
                                ),
                                stderr: String::new(),
                                exit_code: SUCCESS_EXIT_CODE,
                            },
                            Err(error) => CliOutput {
                                stdout: error_envelope(
                                    command,
                                    &format!("soda: {error}"),
                                    Some(USAGE_HINT),
                                    started_at.elapsed().as_millis(),
                                ),
                                stderr: String::new(),
                                exit_code: COMMAND_ERROR_EXIT_CODE,
                            },
                        }
                    }
                    Err(CliCommandError::Invalid(error)) => CliOutput {
                        stdout: error_envelope(
                            command,
                            &format!("soda: {error}"),
                            Some(USAGE_HINT),
                            started_at.elapsed().as_millis(),
                        ),
                        stderr: String::new(),
                        exit_code: INVALID_INPUT_EXIT_CODE,
                    },
                    Err(CliCommandError::Failed(error)) => CliOutput {
                        stdout: error_envelope(
                            command,
                            &format!("soda: {error}"),
                            Some(USAGE_HINT),
                            started_at.elapsed().as_millis(),
                        ),
                        stderr: String::new(),
                        exit_code: COMMAND_ERROR_EXIT_CODE,
                    },
                    Err(CliCommandError::FailedWithHint { error, hint }) => CliOutput {
                        stdout: error_envelope(
                            command,
                            &format!("soda: {error}"),
                            Some(hint),
                            started_at.elapsed().as_millis(),
                        ),
                        stderr: String::new(),
                        exit_code: COMMAND_ERROR_EXIT_CODE,
                    },
                    Err(CliCommandError::FailedWithDetail {
                        error,
                        hint,
                        detail,
                    }) => CliOutput {
                        stdout: error_envelope_with_detail(
                            command,
                            &format!("soda: {error}"),
                            hint,
                            &detail,
                            started_at.elapsed().as_millis(),
                        ),
                        stderr: String::new(),
                        exit_code: COMMAND_ERROR_EXIT_CODE,
                    },
                }
            }

            [command, ..] => unknown_command_output(command, started_at),
        }
    })();
    if let Some(message) = &staging_message {
        output.stderr.push_str("soda: ");
        output.stderr.push_str(message);
        output.stderr.push('\n');
    }
    if staging_managed && !staging_read_only {
        match prepare_staged_index(repo_root.as_ref(), &args, false) {
            Ok((Some(message), _)) if Some(&message) != staging_message.as_ref() => {
                output.stderr.push_str("soda: ");
                output.stderr.push_str(&message);
                output.stderr.push('\n');
            }
            Ok(_) => {}
            Err(error) => {
                let message = format!(
                    "{} finished, but index unstaging failed: {error}",
                    args.first().map_or("", String::as_str)
                );
                if output.exit_code == SUCCESS_EXIT_CODE {
                    output.stdout = error_envelope(
                        args.first().map_or("", String::as_str),
                        &format!("soda: {message}"),
                        Some("Run `sd doctor` to inspect the index."),
                        started_at.elapsed().as_millis(),
                    );
                } else {
                    output.stderr.push_str(&format!("soda: {message}\n"));
                }
                output.exit_code = COMMAND_ERROR_EXIT_CODE;
            }
        }
    }
    if let Some(runtime_journal) = runtime_journal.take() {
        let journal_write_errors = runtime_journal.finish(&output, &hook_journal);
        surface_journal_write_errors(&mut output, journal_write_errors);
    }
    for diagnostic in start_diagnostics {
        output.stderr.push_str("soda: ");
        output.stderr.push_str(&diagnostic);
        output.stderr.push('\n');
    }
    output
}

fn staged_index_error_output(
    command: &str,
    error: &GitRepositoryError,
    started_at: Instant,
) -> CliOutput {
    let recovery_hint = error.recovery_hint();
    CliOutput {
        stdout: error_envelope(
            command,
            &format!("soda: {error}"),
            Some(
                recovery_hint
                    .as_deref()
                    .unwrap_or("Run `sd doctor` to inspect the index."),
            ),
            started_at.elapsed().as_millis(),
        ),
        stderr: String::new(),
        exit_code: COMMAND_ERROR_EXIT_CODE,
    }
}

fn staging_is_read_only(args: &[String]) -> Result<bool, crate::git_engine::GitRepositoryError> {
    let preview = crate::command_contract::has_flag(args, "-n").map_err(|message| {
        crate::git_engine::GitRepositoryError::Index(crate::git_engine::GitErrorDetails {
            code: "InvalidCommandCatalog".to_owned(),
            message,
        })
    })?;
    if preview {
        return Ok(true);
    }
    let command = args.first().map(String::as_str).unwrap_or_default();
    let subcommand = args.get(1).map(String::as_str).unwrap_or_default();
    Ok(match command {
        "" | "-h" | "-V" | "help" | "schema" | "clone" | "doctor" | "annotate" | "chunks"
        | "conflicts" | "describe" | "diff" | "filelog" | "files" | "history" | "journal"
        | "labels" | "materialize" | "opened" | "pack" | "print" | "report" | "status"
        | "tdiff" | "vdiff" => true,
        "config" => matches!(subcommand, "" | "get" | "list" | "path"),
        "stream" => matches!(subcommand, "" | "list" | "show"),
        "shelf" => matches!(subcommand, "" | "list" | "show"),
        "sidequest" => {
            matches!(
                subcommand,
                "" | "list" | "path" | "status" | "history" | "inspect" | "review" | "diagnose"
            ) || (subcommand == "metadata" && args.len() <= 3)
        }
        "hooks" => matches!(subcommand, "" | "status"),
        "dev" => args.get(2).is_none_or(|arg| arg == "status"),
        "recovery" => matches!(subcommand, "" | "scan"),
        _ => false,
    })
}

fn manages_staged_index(args: &[String], read_only: bool) -> bool {
    if args.is_empty() {
        return true;
    }
    match (args[0].as_str(), args.get(1).map(String::as_str)) {
        ("submit" | "resolve" | "revert" | "merge" | "abort" | "continue" | "conflicts", _)
        | ("doctor", Some("fix")) => false,
        ("stream", Some("bind")) => false,
        ("recovery", Some("import")) => false,
        ("pull", _) if args.iter().any(|arg| arg == "-f") => false,
        ("unsubmit", _) => read_only,
        ("apply", _) => read_only,
        _ => true,
    }
}

fn prepare_staged_index(
    repo_root: &Path,
    args: &[String],
    read_only: bool,
) -> Result<(Option<String>, Option<GitRepository>), crate::git_engine::GitRepositoryError> {
    if args.is_empty()
        || matches!(args[0].as_str(), "-h" | "-V" | "help" | "schema" | "clone")
        || (args[0] == "init" && args.len() > 1)
        || (args[0] == "doctor" && args.get(1).is_some_and(|arg| arg == "fix"))
    {
        return Ok((None, None));
    }
    let repository = match crate::git_engine::GitRepository::discover(repo_root) {
        Ok(repository) => repository,
        Err(crate::git_engine::GitRepositoryError::Discover(ref details))
            if details.code == "NotFound" =>
        {
            return Ok((None, None));
        }
        Err(error) => return Err(error),
    };
    let paths = repository.staged_index_paths()?;
    if paths.is_empty() {
        return Ok((None, Some(repository)));
    }
    if read_only {
        return Ok((
            Some(format!(
                "warning: {} path(s) have staged index content; Soda does not use staging. Run `sd doctor fix` to back up the index and unstage it without changing worktree files.",
                paths.len()
            )),
            Some(repository),
        ));
    }
    let backup = repository.unstage_index_paths(&paths)?;
    Ok((
        Some(format!(
            "unstaged {} path(s) without changing worktree files; original index backup: {}",
            paths.len(),
            backup.display()
        )),
        Some(repository),
    ))
}

pub fn render_with_progress(args: Vec<String>) -> CliOutput {
    let command = progress_command(&args);
    progress::terminal(&command, || render(args))
}

fn progress_command(args: &[String]) -> String {
    command_name_from_args(args).unwrap_or("sd").to_owned()
}

fn unknown_command_output(command: &str, started_at: Instant) -> CliOutput {
    let suggestion = suggest_similar_command(command);
    CliOutput {
        stdout: usage_error_envelope(
            command,
            &format!("soda: unknown command '{command}'{suggestion}"),
            USAGE_HINT,
            &format!("sd schema {command}"),
            started_at.elapsed().as_millis(),
        ),
        stderr: String::new(),
        exit_code: INVALID_INPUT_EXIT_CODE,
    }
}

fn suggest_similar_command(command: &str) -> String {
    const MAX_DISTANCE: usize = 3;
    const MIN_SIMILARITY: f64 = 0.4;

    let mut similar = Vec::new();
    let mut best_distance = MAX_DISTANCE;
    for candidate in WORKSPACE_COMMANDS.iter().chain(SPECIAL_PUBLIC_COMMANDS) {
        if candidate.len() <= 1 {
            continue;
        }
        let distance = optimal_string_alignment_distance(command, candidate, MAX_DISTANCE);
        let length = command.len().max(candidate.len());
        let similarity = (length - distance) as f64 / length as f64;
        if similarity <= MIN_SIMILARITY {
            continue;
        }
        if distance < best_distance {
            best_distance = distance;
            similar.clear();
            similar.push(*candidate);
        } else if distance == best_distance {
            similar.push(*candidate);
        }
    }
    similar.sort_unstable();
    similar.dedup();
    match similar.as_slice() {
        [] => String::new(),
        [candidate] => format!("\n(Did you mean {candidate}?)"),
        candidates => format!("\n(Did you mean one of {}?)", candidates.join(", ")),
    }
}

fn optimal_string_alignment_distance(a: &str, b: &str, max_distance: usize) -> usize {
    if a.len().abs_diff(b.len()) > max_distance {
        return a.len().max(b.len());
    }
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut distances = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (index, row) in distances.iter_mut().enumerate() {
        row[0] = index;
    }
    for (index, distance) in distances[0].iter_mut().enumerate() {
        *distance = index;
    }
    for j in 1..=b.len() {
        for i in 1..=a.len() {
            let substitution_cost = usize::from(a[i - 1] != b[j - 1]);
            distances[i][j] = (distances[i - 1][j] + 1)
                .min(distances[i][j - 1] + 1)
                .min(distances[i - 1][j - 1] + substitution_cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                distances[i][j] = distances[i][j].min(distances[i - 2][j - 2] + 1);
            }
        }
    }
    distances[a.len()][b.len()]
}

pub fn extract_explicit_home(args: &[String]) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let mut remaining = Vec::with_capacity(args.len());
    let mut explicit_home = None;
    let mut end_of_options = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if end_of_options {
            remaining.push(arg.clone());
            index += 1;
            continue;
        }
        if arg == "--" {
            remaining.push(arg.clone());
            end_of_options = true;
            index += 1;
            continue;
        }
        if arg == "--home" {
            index += 1;
            let Some(home) = args.get(index) else {
                return Err("missing --home path".to_owned());
            };
            explicit_home = Some(PathBuf::from(home));
            index += 1;
            continue;
        }
        remaining.push(arg.clone());
        index += 1;
    }
    Ok((remaining, explicit_home))
}

fn preprocess_public_args(args: &[String]) -> Result<Vec<String>, String> {
    let (remaining, explicit_home) = preprocess_public_args_inner(args)?;
    if let Some(home) = explicit_home {
        crate::config::set_explicit_home_dir(Some(home));
    }
    Ok(remaining)
}

fn preprocess_public_args_inner(args: &[String]) -> Result<(Vec<String>, Option<PathBuf>), String> {
    let (stripped, explicit_home) = extract_explicit_home(args)?;
    let mut remaining = Vec::with_capacity(stripped.len());
    let mut end_of_options = false;
    let mut index = 0;
    while index < stripped.len() {
        let arg = &stripped[index];
        if end_of_options {
            remaining.push(arg.clone());
            index += 1;
            continue;
        }
        if arg == "--" {
            remaining.push(arg.clone());
            end_of_options = true;
            index += 1;
            continue;
        }
        let sidequest_sparse_paths = remaining.first().is_some_and(|first| first == "sidequest");
        if arg == "-Z" || (arg == "-z" && !sidequest_sparse_paths) {
            index += 1;
            continue;
        }
        if is_public_long_flag(arg) || is_public_multi_character_short_flag(arg) {
            return Err(arg.clone());
        }
        remaining.push(arg.clone());
        index += 1;
    }
    Ok((remaining, explicit_home))
}

fn is_public_long_flag(arg: &str) -> bool {
    arg.strip_prefix("--")
        .and_then(|suffix| suffix.chars().next())
        .is_some_and(|character| character.is_ascii_alphabetic())
}

fn is_public_multi_character_short_flag(arg: &str) -> bool {
    let Some(suffix) = arg.strip_prefix('-') else {
        return false;
    };
    suffix.len() > 1
        && suffix
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphabetic())
        && suffix
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
}

fn public_flag_error(args: &[String], flag: &str, started_at: Instant) -> CliOutput {
    let command = command_name_from_args(args).unwrap_or("sd");
    CliOutput {
        stdout: usage_error_envelope(
            command,
            &format!("soda: public flag {flag} is not allowed. Use a single-letter flag."),
            PUBLIC_FLAG_HINT,
            &format!("sd schema {command}"),
            started_at.elapsed().as_millis(),
        ),
        stderr: String::new(),
        exit_code: INVALID_INPUT_EXIT_CODE,
    }
}

fn command_name_from_args(args: &[String]) -> Option<&str> {
    args.iter()
        .take_while(|arg| arg.as_str() != "--")
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str)
}

fn without_soda_prefix(message: String) -> String {
    message
        .strip_prefix("soda: ")
        .unwrap_or(message.as_str())
        .to_owned()
}

enum SidequestCommandFailure {
    Disabled,
    Invalid {
        message: String,
        hint: &'static str,
    },
    Failed(String),
    CheckFailed(Box<crate::sidequest_process::CheckFailed>),
    ReclaimRetained {
        message: String,
        results: Vec<Value>,
    },
}

fn sidequest_named_target<'a>(verb: &str, args: &'a [String]) -> Option<&'a str> {
    if !matches!(
        verb,
        "path"
            | "metadata"
            | "status"
            | "diagnose"
            | "inspect"
            | "review"
            | "abandon"
            | "reclaim"
            | "close"
            | "recover"
            | "refresh"
            | "finish"
    ) {
        return None;
    }
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        if matches!(arg, "-o" | "-p" | "-d" | "-r" | "-s" | "-t" | "-i") {
            index += 2;
            continue;
        }
        if arg.starts_with('-') {
            index += 1;
            continue;
        }
        return Some(arg);
    }
    None
}

fn resolve_sidequest_policy_repo(
    verb: &str,
    args: &[String],
    repo_root: &Path,
    home_dir: &Path,
) -> PathBuf {
    if let Some(name) = sidequest_named_target(verb, args) {
        if let Ok(registry) = crate::sidequest_registry::read_global_sidequests(home_dir) {
            if let Some(entry) = registry.sidequests.get(name) {
                return PathBuf::from(&entry.repo_root);
            }
        }
    }
    repo_root.to_path_buf()
}

fn add_disabled_state(output: &mut Value) {
    match output {
        Value::Array(items) if items.is_empty() => {
            items.push(serde_json::json!({ "enabled": false }));
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                match item {
                    Value::Object(map) => {
                        map.insert("enabled".to_owned(), Value::Bool(false));
                    }
                    other => {
                        let taken = std::mem::replace(other, Value::Null);
                        *other = serde_json::json!({ "enabled": false, "value": taken });
                    }
                }
            }
        }
        Value::Object(map) => {
            map.insert("enabled".to_owned(), Value::Bool(false));
        }
        other => {
            let taken = std::mem::replace(other, Value::Null);
            *other = serde_json::json!({ "enabled": false, "value": taken });
        }
    }
}

fn merge_disabled_detail(detail_json: &str) -> String {
    let trimmed = detail_json.trim();
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let inner = inner.trim();
        if !inner.is_empty() {
            return format!("{{{inner},\"enabled\":false}}");
        }
    }
    crate::config::SIDEQUEST_DISABLED_DETAIL.to_owned()
}

fn run_sidequest_command(args: &[String], repo_root: &Path, started_at: Instant) -> CliOutput {
    const SIDEQUEST_USAGE_HINT: &str = "Use: sd sidequest start <name> | sd sidequest list | sd sidequest metadata <name> | sd sidequest diagnose [<name>] | sd sidequest finish [<name>] | sd sidequest refresh [<name>] | sd sidequest status [<name>] | sd sidequest close [<name>] | sd sidequest history | sd sidequest inspect <mergeCommit|name> | sd sidequest review <name|mergeCommit> | sd sidequest abandon <name> | sd sidequest path <name> | sd sidequest reclaim [<name>]. Use ordinary 'sd sync' inside bound sidequests for remote updates.";
    let home_dir = match crate::config::platform_home_dir() {
        Ok(home_dir) => home_dir,
        Err(error) => {
            return CliOutput {
                stdout: error_envelope(
                    "sidequest",
                    &format!("soda: {error}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            }
        }
    };
    let verb = args.first().map(String::as_str).unwrap_or("");
    let is_known_verb = matches!(
        verb,
        "list"
            | "path"
            | "metadata"
            | "status"
            | "diagnose"
            | "history"
            | "inspect"
            | "review"
            | "start"
            | "abandon"
            | "reclaim"
            | "recover"
            | "close"
            | "refresh"
            | "finish"
    );
    let disabled = if is_known_verb {
        let policy_repo = resolve_sidequest_policy_repo(verb, args, repo_root, &home_dir);
        match crate::config::sidequests_enabled_for_repo(Some(&policy_repo), &home_dir) {
            Ok(enabled) => !enabled,
            Err(error) => {
                return CliOutput {
                    stdout: error_envelope(
                        "sidequest",
                        &format!("soda: {error}"),
                        Some(USAGE_HINT),
                        started_at.elapsed().as_millis(),
                    ),
                    stderr: String::new(),
                    exit_code: COMMAND_ERROR_EXIT_CODE,
                }
            }
        }
    } else {
        false
    };
    let result = if disabled && matches!(verb, "start" | "finish" | "refresh" | "recover") {
        Err(SidequestCommandFailure::Disabled)
    } else {
        match verb {
            "list" | "path" | "metadata" | "status" | "diagnose" | "history" | "inspect"
            | "review" => {
                crate::sidequest_query::run(args, Some(repo_root), &home_dir).map_err(|error| {
                    let invalid = matches!(
                        error,
                        crate::sidequest_query::SidequestQueryError::Invalid(_)
                    );
                    if invalid {
                        SidequestCommandFailure::Invalid {
                            message: error.to_string(),
                            hint: USAGE_HINT,
                        }
                    } else {
                        SidequestCommandFailure::Failed(error.to_string())
                    }
                })
            }
            "start" => {
                crate::sidequest_start::run(args, repo_root, &home_dir).map_err(|error| match error
                {
                    crate::sidequest_start::SidequestStartError::Disabled => {
                        SidequestCommandFailure::Disabled
                    }
                    crate::sidequest_start::SidequestStartError::Invalid(message) => {
                        SidequestCommandFailure::Invalid {
                            message,
                            hint: USAGE_HINT,
                        }
                    }
                    other => SidequestCommandFailure::Failed(other.to_string()),
                })
            }
            "abandon" | "reclaim" | "recover" | "close" | "refresh" | "finish" => {
                crate::sidequest_lifecycle::run(args, Some(repo_root), &home_dir).map_err(|error| {
                    match error {
                        crate::sidequest_lifecycle::SidequestLifecycleError::Disabled => {
                            SidequestCommandFailure::Disabled
                        }
                        crate::sidequest_lifecycle::SidequestLifecycleError::InvalidInput(
                            message,
                        ) => SidequestCommandFailure::Invalid {
                            message,
                            hint: USAGE_HINT,
                        },
                        crate::sidequest_lifecycle::SidequestLifecycleError::CheckFailed(error) => {
                            SidequestCommandFailure::CheckFailed(error)
                        }
                        crate::sidequest_lifecycle::SidequestLifecycleError::ReclaimRetained {
                            message,
                            results,
                        } => SidequestCommandFailure::ReclaimRetained { message, results },
                        error => SidequestCommandFailure::Failed(error.to_string()),
                    }
                })
            }
            "" => Err(SidequestCommandFailure::Invalid {
                message: "missing sidequest verb".to_owned(),
                hint: USAGE_HINT,
            }),
            other => Err(SidequestCommandFailure::Invalid {
                message: format!("unknown 'sd sidequest' subcommand '{other}'."),
                hint: SIDEQUEST_USAGE_HINT,
            }),
        }
    };
    match result {
        Ok(mut data) => {
            if disabled {
                add_disabled_state(&mut data);
            }
            CliOutput {
                stdout: success_envelope("sidequest", &data, started_at.elapsed().as_millis()),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            }
        }
        Err(SidequestCommandFailure::Disabled) => CliOutput {
            stdout: error_envelope_with_detail(
                "sidequest",
                &format!("soda: {}", crate::config::SIDEQUEST_DISABLED_MESSAGE),
                crate::config::SIDEQUEST_DISABLED_HINT,
                crate::config::SIDEQUEST_DISABLED_DETAIL,
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
        Err(SidequestCommandFailure::Invalid { message, hint }) => CliOutput {
            stdout: if disabled {
                error_envelope_with_detail(
                    "sidequest",
                    &format!("soda: {message}"),
                    hint,
                    crate::config::SIDEQUEST_DISABLED_DETAIL,
                    started_at.elapsed().as_millis(),
                )
            } else {
                error_envelope(
                    "sidequest",
                    &format!("soda: {message}"),
                    Some(hint),
                    started_at.elapsed().as_millis(),
                )
            },
            stderr: String::new(),
            exit_code: INVALID_INPUT_EXIT_CODE,
        },
        Err(SidequestCommandFailure::Failed(message)) => CliOutput {
            stdout: if disabled {
                error_envelope_with_detail(
                    "sidequest",
                    &format!("soda: {message}"),
                    USAGE_HINT,
                    crate::config::SIDEQUEST_DISABLED_DETAIL,
                    started_at.elapsed().as_millis(),
                )
            } else {
                error_envelope(
                    "sidequest",
                    &format!("soda: {message}"),
                    Some(USAGE_HINT),
                    started_at.elapsed().as_millis(),
                )
            },
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
        Err(SidequestCommandFailure::CheckFailed(error)) => {
            let detail = if disabled {
                merge_disabled_detail(&error.detail())
            } else {
                error.detail()
            };
            CliOutput {
                stdout: error_envelope_with_detail(
                    "sidequest",
                    &format!("soda: {}", error.message()),
                    &error.hint(),
                    &detail,
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            }
        }
        Err(SidequestCommandFailure::ReclaimRetained { message, results }) => {
            let mut detail = serde_json::json!({
                "command": "sidequest",
                "results": results,
            });
            if disabled {
                if let Some(map) = detail.as_object_mut() {
                    map.insert("enabled".to_owned(), Value::Bool(false));
                }
            }
            CliOutput {
                stdout: error_envelope_with_detail(
                    "sidequest",
                    &format!("soda: {message}"),
                    "Inspect retained orphaned sidequests and rerun 'sd sidequest reclaim' after resolving the pin or directory conflict.",
                    &detail.to_string(),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: COMMAND_ERROR_EXIT_CODE,
            }
        }
    }
}

fn run_doctor_command(args: &[String], repo_root: &Path, started_at: Instant) -> CliOutput {
    match crate::doctor::run(args, repo_root) {
        Ok(result) => CliOutput {
            stdout: success_envelope("doctor", &result.data, started_at.elapsed().as_millis()),
            stderr: String::new(),
            exit_code: if result.failed { 1 } else { SUCCESS_EXIT_CODE },
        },
        Err(crate::doctor::DoctorError::Invalid(message)) => CliOutput {
            stdout: error_envelope(
                "doctor",
                &format!("soda: {message}"),
                Some(USAGE_HINT),
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: INVALID_INPUT_EXIT_CODE,
        },
        Err(crate::doctor::DoctorError::Failed(message)) => CliOutput {
            stdout: error_envelope(
                "doctor",
                &format!("soda: {message}"),
                Some(USAGE_HINT),
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
    }
}

fn run_config_command(args: &[String], repo_root: &Path, started_at: Instant) -> CliOutput {
    match crate::config::run_cli(repo_root, args) {
        Ok(data) => CliOutput {
            stdout: success_envelope("config", &data, started_at.elapsed().as_millis()),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        },
        Err(crate::config::ConfigCommandError::Invalid { message, hint }) => {
            let (error, hint) = if message.starts_with("Usage:") {
                (message, None)
            } else {
                let error = if message.starts_with("soda:") {
                    message
                } else {
                    format!("soda: {message}")
                };
                (error, (!hint.is_empty()).then_some(hint))
            };
            CliOutput {
                stdout: error_envelope(
                    "config",
                    &error,
                    hint.as_deref(),
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: INVALID_INPUT_EXIT_CODE,
            }
        }
        Err(crate::config::ConfigCommandError::Failed(message)) => CliOutput {
            stdout: error_envelope(
                "config",
                &format!("soda: {message}"),
                Some(USAGE_HINT),
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        },
    }
}

struct LifecycleDispatch {
    dispatch_args: Vec<String>,
    no_hooks: bool,
    preview: bool,
    before_head: Option<String>,
}

fn prepare_lifecycle_dispatch(
    command: &str,
    args: &[String],
    repo_root: &Path,
) -> Result<Option<LifecycleDispatch>, String> {
    if !matches!(command, "pull" | "sync" | "stream") {
        return Ok(None);
    }
    let no_hooks = args.iter().any(|argument| argument == "-k");
    let preview = args.iter().any(|argument| argument == "-n");
    let dispatch_args = args
        .iter()
        .filter(|argument| argument.as_str() != "-k")
        .cloned()
        .collect();
    Ok(Some(LifecycleDispatch {
        dispatch_args,
        no_hooks,
        preview,
        before_head: read_repository_head(repo_root),
    }))
}

fn read_repository_head(repo_root: &Path) -> Option<String> {
    GitRepository::discover(repo_root)
        .ok()
        .and_then(|repository| repository.head_commit().ok())
        .map(|head| head.to_string())
}

fn attach_lifecycle_hook(
    command: &str,
    data: &Value,
    lifecycle: Option<&LifecycleDispatch>,
    after_head: Option<&str>,
    repo_root: &Path,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(Value, Option<crate::hook_protocol::HookResultV1>), String> {
    let Some(lifecycle) = lifecycle else {
        return Ok((data.clone(), None));
    };
    let Some(before_head) = lifecycle.before_head.as_deref() else {
        return Ok((data.clone(), None));
    };
    let Some(after_head) = after_head else {
        return Ok((data.clone(), None));
    };
    if before_head == after_head {
        return Ok((data.clone(), None));
    }

    let (hook_name, argv): (&str, Vec<String>) = match command {
        "pull" => {
            if !data_contains_status(data, "fast-forward") && !data_contains_status(data, "merged")
            {
                return Ok((data.clone(), None));
            }
            ("post-merge", vec!["0".to_owned()])
        }
        "sync" => {
            let Some(entry) = data.as_array().and_then(|items| items.first()) else {
                return Ok((data.clone(), None));
            };
            let pull_status = entry
                .get("pullStatus")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !matches!(pull_status, "fast-forward" | "merged") {
                return Ok((data.clone(), None));
            }
            ("post-merge", vec!["0".to_owned()])
        }
        "stream" => (
            "post-checkout",
            vec![
                before_head.to_owned(),
                after_head.to_owned(),
                "1".to_owned(),
            ],
        ),
        _ => return Ok((data.clone(), None)),
    };

    if matches!(
        crate::hook_protocol::lifecycle_hook_path(repo_root, hook_name),
        Ok(None)
    ) {
        return Ok((data.clone(), None));
    }
    let Some(result) = crate::hook_protocol::run_lifecycle_hook(
        repo_root,
        hook_name,
        argv,
        lifecycle.no_hooks,
        lifecycle.preview,
    ) else {
        return Ok((data.clone(), None));
    };
    hook_journal.push(result.journal_entry());
    let hook_value = serde_json::to_value(&result)
        .map_err(|error| format!("could not render hook result: {error}"))?;
    let attached = if let Some(items) = data.as_array() {
        let mut object = serde_json::Map::new();
        object.insert("hooks".to_owned(), Value::Array(vec![hook_value]));
        object.insert("length".to_owned(), json!(items.len()));
        for (index, item) in items.iter().enumerate() {
            object.insert(index.to_string(), item.clone());
        }
        Value::Object(object)
    } else if let Some(object) = data.as_object() {
        let mut object = object.clone();
        object.insert("hooks".to_owned(), Value::Array(vec![hook_value]));
        Value::Object(object)
    } else {
        json!({ "hooks": [hook_value] })
    };
    Ok((attached, Some(result)))
}

fn data_contains_status(data: &Value, expected: &str) -> bool {
    data.as_array()
        .and_then(|items| items.first())
        .and_then(|entry| entry.get("status"))
        .and_then(Value::as_str)
        == Some(expected)
}

#[derive(Debug)]
enum CliCommandError {
    Invalid(String),
    Failed(String),
    FailedWithHint {
        error: String,
        hint: &'static str,
    },
    FailedWithDetail {
        error: String,
        hint: &'static str,
        detail: String,
    },
}

impl CliCommandError {
    fn message(&self) -> String {
        match self {
            Self::Invalid(message) | Self::Failed(message) => message.clone(),
            Self::FailedWithHint { error, hint } | Self::FailedWithDetail { error, hint, .. } => {
                format!("{error} {hint}")
            }
        }
    }
}

struct RuntimeJournalCapture {
    journal_dir: PathBuf,
    event_id: String,
    started_at: Instant,
    started_ts: String,
    undo: UndoMetadata,
    journal_write_errors: Vec<String>,
}

impl RuntimeJournalCapture {
    #[cfg(test)]
    fn start(
        repo_root: &Path,
        args: &[String],
        started_at: Instant,
        diagnostics: &mut Vec<String>,
    ) -> Option<Self> {
        Self::start_with_repository(repo_root, None, args, started_at, diagnostics)
    }

    fn start_with_repository(
        repo_root: &Path,
        discovered_repository: Option<&GitRepository>,
        args: &[String],
        started_at: Instant,
        diagnostics: &mut Vec<String>,
    ) -> Option<Self> {
        let adopted_context = match discovered_repository {
            Some(repository) => {
                crate::workspace_init::resolve_diagnostic_repository_context_with_repository(
                    repository,
                )
                .map(Some)
            }
            None => crate::workspace_init::resolve_diagnostic_repository_context(repo_root),
        };
        let adopted_context = match adopted_context {
            Ok(Some(context)) if context.paths.meta_path().is_file() => Some(context),
            Ok(_) => None,
            Err(error) => {
                diagnostics.push(format!(
                    "could not resolve diagnostic repository context: {error}"
                ));
                return None;
            }
        };
        let (journal_dir, worktree, recovery) = if let Some(context) = adopted_context {
            let recovery = runtime_recovery_metadata(
                repo_root,
                &context.worktree,
                context.head.as_deref(),
                context.reference.as_deref(),
            );
            (
                context.paths.journal_dir(),
                Some(context.worktree),
                Some(recovery),
            )
        } else {
            let paths = WorkspacePaths::from_repo_root(repo_root);
            let journal_dir = if paths.meta_path().is_file() {
                paths.journal_dir()
            } else {
                crate::config::platform_home_dir()
                    .ok()?
                    .join(".sd")
                    .join("journal")
            };
            (journal_dir, None, None)
        };
        let started_ts = timestamp_now().ok()?;
        let event_id = Uuid::new_v4().to_string();
        let undo = UndoMetadata {
            eligible: Some(false),
            reason: Some(if worktree.is_some() {
                "no supported undo snapshot is available".to_owned()
            } else {
                "no worktree context".to_owned()
            }),
            extra: BTreeMap::from([
                ("command".to_owned(), Value::String(args[0].clone())),
                ("eventId".to_owned(), Value::String(event_id.clone())),
            ]),
            ..UndoMetadata::default()
        };
        let cwd = std::env::current_dir()
            .unwrap_or_else(|_| repo_root.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let record = JournalRecord::Begin {
            v: 1,
            event_id: event_id.clone(),
            ts: started_ts.clone(),
            command: args.first().cloned().unwrap_or_default(),
            argv: args.to_vec(),
            cwd,
            worktree: worktree.clone(),
            pid: std::process::id(),
            sd_version: Some(VERSION.to_owned()),
            recovery,
            undo: Some(undo.clone()),
        };
        let begin_outcome = append_record(
            &journal_dir,
            &record,
            crate::journal::JournalLimits::default(),
        );
        let mut journal_write_errors = Vec::new();
        if let Some(error) = begin_outcome.error.as_deref() {
            let disposition = if begin_outcome.persisted {
                "reported"
            } else {
                "failed"
            };
            journal_write_errors.push(format!("Begin journal write {disposition}: {error}"));
        } else if !begin_outcome.persisted {
            journal_write_errors
                .push("Begin journal write failed: record was not persisted".into());
        }
        Some(Self {
            journal_dir,
            event_id,
            started_at,
            started_ts,
            undo,
            journal_write_errors,
        })
    }

    fn finish(mut self, output: &CliOutput, hook_journal: &[JournalLifecycleHook]) -> Vec<String> {
        let status = if output.exit_code == SUCCESS_EXIT_CODE {
            JournalStatus::Ok
        } else {
            JournalStatus::Error
        };
        let end_ts = timestamp_now().unwrap_or_else(|_| self.started_ts.clone());
        let error_message = if output.exit_code == SUCCESS_EXIT_CODE {
            None
        } else {
            serde_json::from_str::<Value>(&output.stdout)
                .ok()
                .and_then(|value| {
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        };
        let record = JournalRecord::End {
            v: 1,
            event_id: self.event_id,
            ts: end_ts,
            status,
            exit_code: Some(i32::from(output.exit_code)),
            duration_ms: self.started_at.elapsed().as_millis() as u64,
            error_message,
            error: None,
            output_preview: (!output.stdout.is_empty()).then(|| output.stdout.clone()),
            recovery: None,
            lifecycle_hooks: (!hook_journal.is_empty()).then(|| hook_journal.to_vec()),
            undo: Some(self.undo),
        };
        let end_outcome = append_record(
            self.journal_dir,
            &record,
            crate::journal::JournalLimits::default(),
        );
        if let Some(error) = end_outcome.error.as_deref() {
            let disposition = if end_outcome.persisted {
                "reported"
            } else {
                "failed"
            };
            self.journal_write_errors
                .push(format!("End journal write {disposition}: {error}"));
        } else if !end_outcome.persisted {
            self.journal_write_errors
                .push("End journal write failed: record was not persisted".into());
        }
        self.journal_write_errors
    }
}

fn runtime_recovery_metadata(
    repo_root: &Path,
    worktree: &str,
    head: Option<&str>,
    reference: Option<&str>,
) -> RecoveryMetadata {
    let mut extra = BTreeMap::from([
        (
            "repoRoot".to_owned(),
            Value::String(repo_root.to_string_lossy().into_owned()),
        ),
        ("worktree".to_owned(), Value::String(worktree.to_owned())),
    ]);
    if let Some(head) = head {
        extra.insert("head".to_owned(), Value::String(head.to_owned()));
    }
    if let Some(reference) = reference {
        extra.insert("ref".to_owned(), Value::String(reference.to_owned()));
    }
    RecoveryMetadata {
        attempted: Some(false),
        reason: Some("read-only diagnostic context; no recovery was attempted".to_owned()),
        extra,
    }
}

fn surface_journal_write_errors(output: &mut CliOutput, errors: Vec<String>) {
    if errors.is_empty() {
        return;
    }

    let had_trailing_newline = output.stdout.ends_with('\n');
    let Ok(Value::Object(mut envelope)) = serde_json::from_str(&output.stdout) else {
        output.stderr.push_str("soda: ");
        output.stderr.push_str(&errors.join("; "));
        output.stderr.push('\n');
        return;
    };
    let mut reported_errors = envelope
        .remove("journalWriteErrors")
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    reported_errors.extend(errors.iter().cloned().map(Value::String));
    envelope.insert(
        "journalWriteErrors".to_owned(),
        Value::Array(reported_errors),
    );
    match serde_json::to_string(&Value::Object(envelope)) {
        Ok(mut serialized) => {
            if had_trailing_newline {
                serialized.push('\n');
            }
            output.stdout = serialized;
        }
        Err(error) => {
            output
                .stderr
                .push_str("soda: could not serialize journal write diagnostics: ");
            output.stderr.push_str(&error.to_string());
            output.stderr.push_str("; ");
            output.stderr.push_str(&errors.join("; "));
            output.stderr.push('\n');
        }
    }
}

#[cfg(test)]
#[test]
fn runtime_journal_write_errors_preserve_plain_output_and_return_stderr() {
    let mut output = CliOutput {
        stdout: "plain stdout\n".to_owned(),
        stderr: String::new(),
        exit_code: SUCCESS_EXIT_CODE,
    };

    surface_journal_write_errors(&mut output, vec!["ERROR".to_owned()]);

    assert_eq!(output.stdout, "plain stdout\n");
    assert_eq!(output.exit_code, SUCCESS_EXIT_CODE);
    assert_eq!(output.stderr, "soda: ERROR\n");
}

const WORKSPACE_COMMANDS: &[&str] = &[
    "change",
    "reword",
    "move",
    "revert",
    "undo",
    "redo",
    "submit",
    "unsubmit",
    "assign",
    "annotate",
    "abort",
    "continue",
    "chunk",
    "chunks",
    "conflicts",
    "resolve",
    "merge",
    "describe",
    "diff",
    "pack",
    "apply",
    "materialize",
    "filelog",
    "files",
    "history",
    "hooks",
    "dev",
    "journal",
    "init",
    "connect",
    "clone",
    "uninit",
    "label",
    "labels",
    "opened",
    "print",
    "shelf",
    "status",
    "stream",
    "pull",
    "push",
    "sync",
    "update",
    "rewind",
    "clean",
    "report",
    "recovery",
    "repair",
];

const SPECIAL_PUBLIC_COMMANDS: &[&str] = &[
    "help",
    "schema",
    "config",
    "doctor",
    "sidequest",
    "tdiff",
    "vdiff",
];

fn is_workspace_command(command: &str) -> bool {
    WORKSPACE_COMMANDS.contains(&command)
}

fn is_public_dispatch_command(command: &str) -> bool {
    is_workspace_command(command) || SPECIAL_PUBLIC_COMMANDS.contains(&command)
}

fn run_workspace_command(
    command: &str,
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, CliCommandError> {
    if !matches!(
        command,
        "merge"
            | "abort"
            | "continue"
            | "unsubmit"
            | "submit"
            | "conflicts"
            | "resolve"
            | "init"
            | "connect"
            | "clone"
            | "uninit"
            | "describe"
            | "diff"
            | "files"
            | "history"
            | "hooks"
            | "dev"
            | "report"
            | "recovery"
            | "repair"
            | "labels"
            | "print"
            | "status"
            | "update"
    ) {
        crate::workspace_init::transaction_barrier(repo_root, timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    match command {
        "change" => run_change(args, repo_root),
        "reword" => run_reword(args, repo_root),
        "move" => run_move(args, repo_root, journal_event_id),
        "revert" => run_revert(args, repo_root, journal_event_id),
        "undo" => run_history_move(args, repo_root, HistoryDirection::Undo),
        "redo" => run_history_move(args, repo_root, HistoryDirection::Redo),
        "submit" => run_submit(args, repo_root, journal_event_id, hook_journal),
        "unsubmit" => crate::unsubmit::run(args, repo_root).map_err(|error| match error {
            crate::unsubmit::UnsubmitError::Invalid(message) => CliCommandError::Invalid(message),
            crate::unsubmit::UnsubmitError::Failed(message) => CliCommandError::Failed(message),
        }),
        "assign" => run_assign(args, repo_root),
        "annotate" => crate::annotate::run(args, repo_root).map_err(|error| match error {
            crate::annotate::AnnotateError::Invalid(message) => CliCommandError::Invalid(message),
            crate::annotate::AnnotateError::Failed(message) => CliCommandError::Failed(message),
        }),
        "chunk" => run_chunk(args, repo_root),
        "chunks" => run_chunks(args, repo_root),
        "conflicts" => crate::conflicts::run(args, repo_root).map_err(|error| match error {
            crate::conflicts::ConflictsError::Invalid(message) => CliCommandError::Invalid(message),
            crate::conflicts::ConflictsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "resolve" => crate::resolve::run(args, repo_root).map_err(|error| match error {
            crate::resolve::ResolveError::Invalid(message) => CliCommandError::Invalid(message),
            crate::resolve::ResolveError::Failed(message) => CliCommandError::Failed(message),
        }),
        "abort" | "continue" => {
            if !args.is_empty() {
                return Err(CliCommandError::Invalid(format!("usage: {command}")));
            }
            crate::merge::run(&[command.to_owned()], repo_root).map_err(|error| match error {
                crate::merge::MergeError::Invalid(message) => CliCommandError::Invalid(message),
                crate::merge::MergeError::Failed(message) => CliCommandError::Failed(message),
            })
        }
        "merge" => crate::merge::run(args, repo_root).map_err(|error| match error {
            crate::merge::MergeError::Invalid(message) => CliCommandError::Invalid(message),
            crate::merge::MergeError::Failed(message) => CliCommandError::Failed(message),
        }),
        "describe" => crate::describe::run(args, repo_root).map_err(|error| match error {
            crate::describe::DescribeError::Invalid(message) => CliCommandError::Invalid(message),
            crate::describe::DescribeError::Failed(message) => CliCommandError::Failed(message),
        }),
        "diff" => crate::diff::run(args, repo_root).map_err(|error| match error {
            crate::diff::DiffError::Invalid(message) => CliCommandError::Invalid(message),
            crate::diff::DiffError::Failed(message) => CliCommandError::Failed(message),
        }),
        "pack" | "apply" | "materialize" => {
            crate::dpk_ops::run(command, args, repo_root, journal_event_id).map_err(|error| {
                match error {
                    crate::dpk_ops::DpkOpsError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::dpk_ops::DpkOpsError::Failed(message) => {
                        CliCommandError::Failed(message)
                    }
                }
            })
        }
        "filelog" => crate::filelog::run(args, repo_root).map_err(|error| match error {
            crate::filelog::FilelogError::Invalid(message) => CliCommandError::Invalid(message),
            crate::filelog::FilelogError::Failed(message) => CliCommandError::Failed(message),
        }),
        "history" => crate::history::run(args, repo_root).map_err(|error| match error {
            crate::history::HistoryError::Invalid(message) => CliCommandError::Invalid(message),
            crate::history::HistoryError::Failed(message) => CliCommandError::Failed(message),
        }),
        "hooks" => crate::hooks::run_hooks(args, repo_root).map_err(|error| match error {
            crate::hooks::HooksCommandError::Invalid(message) => CliCommandError::Invalid(message),
            crate::hooks::HooksCommandError::Failed(message) => CliCommandError::Failed(message),
        }),
        "report" => crate::report::run(args, repo_root).map_err(|error| match error {
            crate::report::ReportError::Invalid(message) => CliCommandError::Invalid(message),
            crate::report::ReportError::Failed(message) => CliCommandError::Failed(message),
        }),
        "recovery" => crate::recovery::run(args, repo_root).map_err(|error| match error {
            crate::recovery::RecoveryError::Invalid(message) => {
                CliCommandError::Invalid(without_soda_prefix(message))
            }
            crate::recovery::RecoveryError::Failed(message) => {
                CliCommandError::Failed(without_soda_prefix(message))
            }
        }),
        "repair" => crate::repair::run(args, repo_root).map_err(|error| match error {
            crate::repair::RepairError::Invalid(message) => CliCommandError::Invalid(message),
            crate::repair::RepairError::Failed(message) => CliCommandError::Failed(message),
        }),
        "dev" => crate::hooks::run_dev(args, repo_root).map_err(|error| match error {
            crate::hooks::HooksCommandError::Invalid(message) => CliCommandError::Invalid(message),
            crate::hooks::HooksCommandError::Failed(message) => CliCommandError::Failed(message),
        }),
        "journal" => run_journal(args, repo_root),
        "update" => crate::update::run(args, repo_root).map_err(|error| match error {
            crate::update::UpdateError::Invalid(message) => CliCommandError::Invalid(message),
            crate::update::UpdateError::Failed(message) => CliCommandError::Failed(message),
        }),
        "init" | "connect" | "clone" | "uninit" => crate::lifecycle::run(command, args, repo_root)
            .map_err(|error| match error {
                crate::lifecycle::LifecycleError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::lifecycle::LifecycleError::Failed(message) => {
                    CliCommandError::Failed(message)
                }
            }),
        "label" => crate::labels::run_label(args, repo_root).map_err(|error| match error {
            crate::labels::LabelsError::Invalid(message) => CliCommandError::Invalid(message),
            crate::labels::LabelsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "files" => crate::files::run(args, repo_root).map_err(|error| match error {
            crate::files::FilesError::Invalid(message) => CliCommandError::Invalid(message),
            crate::files::FilesError::Failed(message) => CliCommandError::Failed(message),
        }),
        "labels" => crate::labels::run(args, repo_root).map_err(|error| match error {
            crate::labels::LabelsError::Invalid(message) => CliCommandError::Invalid(message),
            crate::labels::LabelsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "opened" => run_opened(args, repo_root),
        "print" => crate::print::run(args, repo_root).map_err(|error| match error {
            crate::print::PrintError::Invalid(message) => CliCommandError::Invalid(message),
            crate::print::PrintError::Failed(message) => CliCommandError::Failed(message),
        }),
        "shelf" => run_shelf(args, repo_root),
        "status" => crate::status::run(args, repo_root).map_err(|error| match error {
            crate::status::StatusError::Invalid(message) => CliCommandError::Invalid(message),
            crate::status::StatusError::Failed(message) => CliCommandError::Failed(message),
        }),
        "stream" => crate::stream_ops::run_stream(args, repo_root).map_err(|error| match error {
            crate::stream_ops::StreamOpsError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::stream_ops::StreamOpsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "pull" | "push" | "sync" => {
            crate::remote_sync::run_with_hook_journal(command, args, repo_root, hook_journal)
                .map_err(|error| match error {
                    crate::remote_sync::RemoteSyncError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::remote_sync::RemoteSyncError::Failed(message) => {
                        CliCommandError::Failed(message)
                    }
                    crate::remote_sync::RemoteSyncError::SidequestsDisabled => {
                        CliCommandError::FailedWithDetail {
                            error: crate::config::SIDEQUEST_DISABLED_MESSAGE.to_owned(),
                            hint: crate::config::SIDEQUEST_DISABLED_HINT,
                            detail: crate::config::SIDEQUEST_DISABLED_DETAIL.to_owned(),
                        }
                    }
                })
        }
        "rewind" | "clean" => {
            crate::stream_ops::run(command, args, repo_root).map_err(|error| match error {
                crate::stream_ops::StreamOpsError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::stream_ops::StreamOpsError::Failed(message) => {
                    CliCommandError::Failed(message)
                }
            })
        }
        _ => Err(CliCommandError::Invalid(format!(
            "unsupported command '{command}'"
        ))),
    }
}

fn workspace_context(repo_root: &Path) -> Result<WorkspaceContext, CliCommandError> {
    let timestamp = timestamp_now()?;
    let context = cli_workspace(repo_root, timestamp)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let history_path = context.store.undo_history_path();
    let journal_path = history_restore_journal_path(&history_path);
    if journal_path.exists() {
        recover_history_restore(&history_path, context.store.undo_lock_path()).map_err(
            |error| CliCommandError::Failed(format!("undo history recovery failed: {error}")),
        )?;
    }
    let redo_journal_path = redo_retention_journal_path(&history_path);
    if redo_journal_path.exists() {
        recover_redo_retaining_stashes_with_lock(
            &history_path,
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
        )
        .map_err(|error| {
            CliCommandError::Failed(format!("redo retention recovery failed: {error}"))
        })?;
    }
    Ok(context)
}

fn timestamp_now() -> Result<String, CliCommandError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| CliCommandError::Failed("system clock is before Unix epoch".to_owned()))?;
    Ok(elapsed.as_millis().to_string())
}

fn repo_relative_argument(repo_root: &Path, argument: &str) -> Result<String, CliCommandError> {
    let relative = repo_relative_argument_preserving_case(repo_root, argument)?;
    Ok(normalize_workspace_path(&relative))
}

fn repo_relative_argument_preserving_case(
    repo_root: &Path,
    argument: &str,
) -> Result<String, CliCommandError> {
    if argument.trim().is_empty() {
        return Err(CliCommandError::Invalid(
            "file path must not be empty".to_owned(),
        ));
    }
    let path = Path::new(argument);
    let relative = if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        argument.replace('\\', "/")
    };
    let normalized = normalize_workspace_path_preserving_case(&relative);
    if normalized.is_empty()
        || normalized == "."
        || normalized.split('/').any(|component| component == "..")
    {
        return Err(CliCommandError::Invalid(format!(
            "path '{argument}' must stay inside the repository"
        )));
    }
    Ok(normalized)
}

fn state_relative_path(repo_root: &Path, workspace_path: &str) -> String {
    normalize_workspace_path(&git_relative_path(repo_root, workspace_path))
}

fn collect_git_tree_path_keys(
    repository: &Repository,
    tree: &git2::Tree<'_>,
    prefix: &[u8],
    keys: &mut BTreeSet<Vec<u8>>,
) -> Result<(), git2::Error> {
    for entry in tree.iter() {
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(entry.name_bytes());
        keys.insert(path.clone());
        if entry.kind() == Some(git2::ObjectType::Tree) {
            let subtree = repository.find_tree(entry.id())?;
            collect_git_tree_path_keys(repository, &subtree, &path, keys)?;
        }
    }
    Ok(())
}

fn lifecycle_requires_typed_ownership_guard(args: &[String]) -> bool {
    let Some(command) = args.first().map(String::as_str) else {
        return false;
    };
    match command {
        "pull" | "sync" | "apply" | "undo" | "redo" | "rewind" | "resolve" | "merge" | "abort"
        | "continue" => true,
        "pack" => !args.iter().any(|arg| arg == "-i" || arg == "-v"),
        "shelf" => matches!(args.get(1).map(String::as_str), Some("save" | "restore")),
        "assign" | "chunk" => true,
        _ => false,
    }
}

fn reject_history_target_typed_ownership(
    repo_root: &Path,
    args: &[String],
) -> Result<(), CliCommandError> {
    let direction = match args.first().map(String::as_str) {
        Some("undo") => HistoryDirection::Undo,
        Some("redo") => HistoryDirection::Redo,
        _ => return Ok(()),
    };
    let (event_id, _dry_run) = parse_history_move_args(&args[1..], direction)?;
    let context = match crate::workspace_init::resolve_diagnostic_repository_context(repo_root) {
        Ok(Some(context)) => context,
        Ok(None) => {
            return Err(CliCommandError::Failed(
                "could not resolve the Soda workspace for history restore".to_owned(),
            ));
        }
        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
    };
    let history_path = context.paths.journal_undo_history_path();
    let history =
        read_history(&history_path).map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan = match prepare_history_restore(&history, direction, &event_id) {
        Ok(plan) => plan,
        Err(crate::undo::HistoryRestorePlanError::History(_)) => return Ok(()),
        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
    };
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    assert_snapshot_ownership_supported(Path::new(&source_snapshot.file), &manifest)
        .map_err(CliCommandError::Failed)?;
    Ok(())
}

fn matching_git_path_keys(keys: &BTreeSet<Vec<u8>>, folded: &str) -> Vec<Vec<u8>> {
    keys.iter()
        .filter_map(|key| {
            std::str::from_utf8(key)
                .ok()
                .filter(|path| normalize_workspace_path(path) == folded)
                .map(|_| key.clone())
        })
        .collect()
}

fn canonicalize_submit_paths(
    context: &WorkspaceContext,
    state: &mut PendingState,
    changelist: &str,
) -> Result<(), CliCommandError> {
    let head = context
        .repository
        .optional_head_commit()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let head_paths = match head {
        Some(head) => context
            .repository
            .list_tree(head)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
            .into_iter()
            .filter(|entry| entry.kind == Some(git2::ObjectType::Blob))
            .map(|entry| entry.path)
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    let repository = context.repository.native_repository();
    let mut head_keys = None;
    let mut index_keys = None;
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = repository
        .statuses(Some(&mut options))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let worktree_paths = statuses
        .iter()
        .map(|entry| {
            entry
                .path()
                .map(str::to_owned)
                .map_err(|error| CliCommandError::Failed(error.to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let Some(files) = state
        .changelists
        .get_mut(changelist)
        .map(|value| &mut value.files)
    else {
        return Ok(());
    };
    for file in files {
        if file.action == "move" {
            continue;
        }
        let path = git_relative_path(&context.repo_root, &file.workspace_path);
        let folded = normalize_workspace_path(&path);
        let candidates = if file.action == "add" {
            &worktree_paths
        } else {
            &head_paths
        };
        if let Some(exact) = candidates.iter().find(|candidate| **candidate == path) {
            file.workspace_path = git_relative_path(&context.repo_root, &exact.clone());
            continue;
        }
        let mut matches = candidates
            .iter()
            .chain(worktree_paths.iter())
            .filter(|candidate| normalize_workspace_path(candidate) == folded)
            .collect::<std::collections::BTreeSet<_>>();
        let Some(canonical) = matches.pop_first() else {
            if file.action == "add" {
                if head_keys.is_none() && head.is_some() {
                    let head_tree = repository
                        .find_commit(head.ok_or_else(|| {
                            CliCommandError::Failed(
                                "Git HEAD path identities were not loaded".to_owned(),
                            )
                        })?)
                        .and_then(|commit| commit.tree())
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let mut keys = BTreeSet::new();
                    collect_git_tree_path_keys(repository, &head_tree, &[], &mut keys)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    head_keys = Some(keys);
                }
                let matching_head_keys = matching_git_path_keys(
                    head_keys.as_ref().ok_or_else(|| {
                        CliCommandError::Failed(
                            "Git HEAD path identities were not loaded".to_owned(),
                        )
                    })?,
                    &folded,
                );
                if matching_head_keys.len() > 1 {
                    return Err(CliCommandError::Failed(format!(
                        "multiple Git HEAD paths match '{path}'"
                    )));
                }
                if matching_head_keys.len() == 1 {
                    if index_keys.is_none() {
                        let index = repository
                            .index()
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        index_keys = Some(
                            index
                                .iter()
                                .map(|entry| entry.path)
                                .collect::<BTreeSet<_>>(),
                        );
                    }
                    let matching_index_keys = matching_git_path_keys(
                        index_keys.as_ref().ok_or_else(|| {
                            CliCommandError::Failed(
                                "Git index path identities were not loaded".to_owned(),
                            )
                        })?,
                        &folded,
                    );
                    if matching_index_keys.len() > 1 {
                        return Err(CliCommandError::Failed(format!(
                            "multiple Git index paths match '{path}'"
                        )));
                    }
                    if matching_index_keys
                        .first()
                        .is_some_and(|index_key| *index_key != matching_head_keys[0])
                    {
                        return Err(CliCommandError::Failed(format!(
                            "multiple Git paths match '{path}'"
                        )));
                    }
                    let head_files = head_paths
                        .iter()
                        .filter(|candidate| normalize_workspace_path(candidate) == folded)
                        .collect::<std::collections::BTreeSet<_>>();
                    if head_files.len() == 1 {
                        let canonical = *head_files.first().ok_or_else(|| {
                            CliCommandError::Failed(
                                "Git HEAD file identity was not resolved".to_owned(),
                            )
                        })?;
                        let canonical = git_relative_path(&context.repo_root, canonical);
                        let head_bytes = context
                            .repository
                            .read_head_worktree_form(Path::new(&canonical))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        let worktree_bytes = context
                            .repository
                            .read_worktree_bytes(Path::new(&canonical))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        if matches!((head_bytes, worktree_bytes), (Some(head), Some(work)) if head == work)
                        {
                            file.workspace_path =
                                git_relative_path(&context.repo_root, &canonical.clone());
                            continue;
                        }
                    }
                }
            }
            return Err(CliCommandError::Failed(format!(
                "Git has no file matching '{path}'"
            )));
        };
        if !matches.is_empty() {
            return Err(CliCommandError::Failed(format!(
                "multiple Git paths match '{path}'"
            )));
        }
        file.workspace_path = canonical.clone();
    }
    Ok(())
}

fn git_relative_path(repo_root: &Path, workspace_path: &str) -> String {
    // Git paths keep the opened path's case. Windows pending identity is
    // case-insensitive, but a lowercased Git path is a different tree entry.
    let path = Path::new(workspace_path);
    if path.is_absolute() {
        rel_repo_path(path, repo_root)
    } else {
        workspace_path.replace('\\', "/")
    }
}

fn prepare_pending_for_history_restore(
    pending: &PendingState,
    repo_root: &Path,
    source_worktree_paths: &[String],
    target_worktree_paths: &[String],
) -> PendingState {
    let mut pending_for_restore = pending.clone();
    for changelist in pending_for_restore.changelists.values_mut() {
        for file in &mut changelist.files {
            let path = state_relative_path(repo_root, &file.workspace_path);
            let was_in_source = source_worktree_paths.iter().any(|source| source == &path);
            let is_in_target = target_worktree_paths.iter().any(|target| target == &path);
            if file.action == "add" && was_in_source && !is_in_target {
                file.action = "delete".to_owned();
            }
        }
    }
    pending_for_restore
}

fn opened_entry(
    state: &PendingState,
    repo_root: &Path,
    requested_path: &str,
) -> Option<(String, String, String)> {
    state.changelists.iter().find_map(|(changelist, value)| {
        value.files.iter().find_map(|file| {
            (state_relative_path(repo_root, &file.workspace_path) == requested_path).then(|| {
                (
                    changelist.clone(),
                    file.workspace_path.clone(),
                    file.depot_path.clone(),
                )
            })
        })
    })
}

fn run_change(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let name = match args {
        [name] => name.as_str(),
        [command, name] if command == "delete" => {
            let context = workspace_context(repo_root)?;
            let timestamp = timestamp_now()?;
            context
                .store
                .delete_changelist(name, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            return Ok(json!([{ "cl": name, "action": "deleted" }]));
        }
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: change <name> | change delete <cl>".to_owned(),
            ));
        }
    };
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let action = if state.changelists.contains_key(name) {
        "exists"
    } else {
        context
            .store
            .create_changelist(name, "", &timestamp)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        "created"
    };
    Ok(json!([{ "cl": name, "action": action }]))
}

fn run_reword(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    const USAGE: &str =
        "usage: reword [HEAD] -d <description> | reword -c <changelist> -d <description>";

    match args {
        [description_flag, description] if description_flag == "-d" => {
            let repository = GitRepository::discover(repo_root)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let rewritten = repository
                .reword_head_commit(description)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            Ok(json!([{
                "commit": "HEAD",
                "oid": rewritten.to_string(),
                "description": description
            }]))
        }
        [commitish, description_flag, description] if description_flag == "-d" => {
            if commitish == "HEAD" {
                let repository = GitRepository::discover(repo_root)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                let rewritten = repository
                    .reword_head_commit(description)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                Ok(json!([{
                    "commit": "HEAD",
                    "oid": rewritten.to_string(),
                    "description": description
                }]))
            } else if commitish == "-c" || commitish == "-d" {
                Err(CliCommandError::Invalid(USAGE.to_owned()))
            } else {
                Err(CliCommandError::Failed(
                    "reword commit mode only accepts HEAD".to_owned(),
                ))
            }
        }
        [changelist_flag, name, description_flag, description]
            if changelist_flag == "-c" && description_flag == "-d" =>
        {
            let context = workspace_context(repo_root)?;
            let timestamp = timestamp_now()?;
            match context
                .store
                .reword_changelist(name, description, &timestamp)
            {
                Ok(()) => Ok(json!([{ "cl": name, "description": description }])),
                Err(WorkspaceStoreError::Workspace(WorkspaceOpError::MissingChangelist(_))) => {
                    Err(CliCommandError::Failed(format!("Change {name} unknown.")))
                }
                Err(error) => Err(CliCommandError::Failed(error.to_string())),
            }
        }
        _ => Err(CliCommandError::Invalid(USAGE.to_owned())),
    }
}

fn reject_native_typed_ownership(
    state: &PendingState,
    allow_resolved_text_revert: bool,
) -> Result<(), CliCommandError> {
    if state.transition.is_some() {
        return Err(CliCommandError::Failed(
            "native typed ownership support is required for native submit and revert: an ownership transition is still pending".to_owned(),
        ));
    }
    if let Some(ownership) = &state.ownership {
        for (path, checkpoint) in ownership {
            let crate::sidecar::OwnershipCheckpoint::Text(text) = checkpoint else {
                return Err(CliCommandError::Failed(format!(
                    "unsupported unresolved-file checkpoint for {path}; resolve its ownership claims with current TypeScript Soda before native submit or revert"
                )));
            };
            let decode = |image: &str| {
                crate::resolution_cache::decode_base64(image).map_err(|error| {
                    CliCommandError::Failed(format!(
                        "unsupported typed text regions for {path}: {error}"
                    ))
                })
            };
            let base = decode(&text.base)?;
            let work = decode(&text.work)?;
            crate::chunks::resolve_typed_ownership_regions(checkpoint, &base, &work).map_err(
                |error| {
                    CliCommandError::Failed(format!(
                        "unsupported typed text regions for {path}: {error}"
                    ))
                },
            )?;
            if allow_resolved_text_revert {
                continue;
            }
        }
        if allow_resolved_text_revert {
            return Ok(());
        }
        let path = ownership
            .keys()
            .next()
            .map_or("<empty ownership>", String::as_str);
        return Err(CliCommandError::Failed(format!(
            "unsupported typed text regions for {path}: native submit and revert undo snapshots cannot preserve ownership checkpoints; keep ownership unchanged and use current TypeScript Soda"
        )));
    }
    Ok(())
}

fn reject_native_typed_ownership_before_context(
    repo_root: &Path,
    allow_resolved_text_revert: bool,
) -> Result<(), CliCommandError> {
    let worktrees = WorkspacePaths::from_repo_root(repo_root).worktrees_root();
    let entries = match fs::read_dir(worktrees) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(CliCommandError::Failed(format!(
                "cannot inspect pending typed ownership: {error}"
            )));
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                return Err(CliCommandError::Failed(format!(
                    "cannot inspect pending typed ownership: {error}"
                )));
            }
        };
        if !entry
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false)
        {
            continue;
        }
        let pending_path = entry.path().join("pending.json");
        if !pending_path.is_file() {
            continue;
        }
        let (state, _) = crate::sidecar::read_pending(
            &pending_path,
            crate::workspace::default_pending_state("early typed ownership guard"),
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        reject_native_typed_ownership(&state, allow_resolved_text_revert)?;
    }
    Ok(())
}

fn run_move(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, CliCommandError> {
    run_move_with_pending_applier(
        args,
        repo_root,
        journal_event_id,
        crate::move_ops::apply_pending_moves,
    )
}

fn run_move_with_pending_applier<F>(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    apply_pending: F,
) -> Result<Value, CliCommandError>
where
    F: FnOnce(
        &WorkspaceContext,
        &crate::move_ops::MovePlan,
        &crate::move_ops::MoveOptions,
        &str,
    ) -> Result<crate::sidecar::PendingState, crate::move_ops::MoveError>,
{
    let parsed = crate::move_ops::parse_args(args).map_err(|error| match error {
        crate::move_ops::MoveError::Invalid(message) => CliCommandError::Invalid(message),
        crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
    })?;
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    reconcile_auto_discovered_files_with_lock(&context, &timestamp)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let before_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan =
        crate::move_ops::plan_moves(&context, &before_state, &parsed).map_err(
            |error| match error {
                crate::move_ops::MoveError::Invalid(message) => CliCommandError::Invalid(message),
                crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
            },
        )?;
    if parsed.dry_run {
        return Ok(crate::move_ops::render_output(&plan, true, None));
    }

    let snapshot_paths = crate::move_ops::snapshot_paths(&plan);

    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let before = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::Before,
        &timestamp,
        &before_state,
        &snapshot_paths,
    )?;

    let disk_tx = match crate::move_ops::execute_disk_moves(&context.repo_root, &plan) {
        Ok(tx) => tx,
        Err(failure) => {
            if failure.rollback_errors.is_empty() {
                let _ = cleanup_history_snapshot(Path::new(&before.file));
                return Err(match failure.error {
                    crate::move_ops::MoveError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
                });
            }
            // Rollback was incomplete: preserve the before-snapshot on disk so recovery
            // remains possible and surface its path in the error message.
            return Err(CliCommandError::Failed(format!(
                "{}; disk rollback failed ({}); recovery snapshot preserved at '{}'",
                failure.error,
                failure.rollback_errors.join("; "),
                before.file
            )));
        }
    };

    if let Err(error) = apply_pending(&context, &plan, &parsed, &timestamp) {
        match disk_tx.rollback() {
            Ok(()) => {
                let _ = cleanup_history_snapshot(Path::new(&before.file));
                return Err(match error {
                    crate::move_ops::MoveError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::move_ops::MoveError::Failed(message) => CliCommandError::Failed(message),
                });
            }
            Err(rollback_errors) => {
                return Err(CliCommandError::Failed(format!(
                    "{error}; disk rollback failed ({}); recovery snapshot preserved at '{}'",
                    rollback_errors.join("; "),
                    before.file
                )));
            }
        }
    }

    disk_tx.commit();

    let after_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let after = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::After,
        &timestamp,
        &after_state,
        &snapshot_paths,
    )?;
    let retention = read_undo_retention(context.store.workspace_root())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    record_successful_mutation_with_retention(
        context.store.undo_history_path(),
        context.store.undo_lock_path(),
        context.store.undo_snapshot_root(),
        UndoOperation {
            extra: BTreeMap::new(),
            event_id: event_id.clone(),
            command: "move".to_owned(),
            argv: args.to_vec(),
            worktree: context.worktree.clone(),
            status: UndoStatus::Ok,
            recorded_at: timestamp.clone(),
            before,
            after,
            worktree_extra: Some(json!(snapshot_paths)),
            stash: None,
        },
        &timestamp,
        retention,
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(crate::move_ops::render_output(
        &plan,
        false,
        Some(&event_id),
    ))
}

fn run_revert(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
) -> Result<Value, CliCommandError> {
    reject_native_typed_ownership_before_context(repo_root, true)?;
    let mut all = false;
    let mut force = false;
    let mut changelist = None;
    let mut paths = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-a" => all = true,
            "-c" => {
                index += 1;
                let Some(name) = args.get(index) else {
                    return Err(CliCommandError::Invalid(
                        "usage: revert [-f] [-a] [-c <changelist>] <path-or-change>...".to_owned(),
                    ));
                };
                changelist = Some(name.as_str());
            }
            "-f" => force = true,

            argument if argument.starts_with('-') => {
                return Err(CliCommandError::Invalid(
                    "usage: revert [-f] [-a] [-c <changelist>] <path-or-change>...".to_owned(),
                ));
            }
            "." => all = true,
            path => paths.push(repo_relative_argument(repo_root, path)?),
        }
        index += 1;
    }
    if all && !paths.is_empty() {
        return Err(CliCommandError::Invalid(
            "-a and file arguments are mutually exclusive".to_owned(),
        ));
    }
    if !all && paths.is_empty() {
        return Err(CliCommandError::Invalid(
            "revert requires -a or at least one file path".to_owned(),
        ));
    }
    if force && (all || changelist.is_some() || paths.len() != 1) {
        return Err(CliCommandError::Invalid(
            "-f is only valid when reverting one submitted change".to_owned(),
        ));
    }

    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let guard_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&guard_state, true)?;
    if !all && changelist.is_none() && paths.len() == 1 {
        let candidate = &paths[0];
        let mut state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        let mut opened = find_opened_file(&state, candidate).is_some();
        if state.changelists.contains_key(candidate) {
            return Err(CliCommandError::Failed(format!(
                "cannot revert pending changelist '{candidate}' as a submitted change"
            )));
        }
        if !opened && fs::metadata(repo_root.join(candidate)).is_ok() {
            reconcile_auto_discovered_files_with_lock(&context, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            state = context
                .store
                .read(timestamp.clone())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            opened = find_opened_file(&state, candidate).is_some();
        }
        if !opened {
            match context.repository.resolve_commitish(candidate) {
                Ok(commit) => {
                    let metadata = read_repo_meta(&context.repo_root)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(
                                "repository metadata is missing; initialize the workspace first"
                                    .to_owned(),
                            )
                        })?;
                    let result = context
                        .store
                        .revert_submitted_change(
                            &context.repo_root,
                            &context.repository,
                            &metadata.clone_prefix,
                            commit,
                            force,
                            &timestamp,
                        )
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    return Ok(json!([{
                        "cl": result.changelist,
                        "revertOf": result.target,
                        "paths": result.paths,
                    }]));
                }
                Err(error) if looks_like_revision(candidate) => {
                    return Err(CliCommandError::Failed(error.to_string()));
                }
                Err(_) if force => {
                    return Err(CliCommandError::Invalid(
                        "-f is only valid when reverting one submitted change".to_owned(),
                    ));
                }
                Err(_) => {}
            }
        }
    }
    reconcile_auto_discovered_files_with_lock(&context, &timestamp)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let before_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&before_state, true)?;
    let planned_targets =
        crate::workspace_ops::select_revert_targets(&before_state, &paths, changelist, all)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut target_paths = Vec::with_capacity(planned_targets.len() * 2);
    for target in &planned_targets {
        target_paths.push(git_relative_path(repo_root, &target.file.workspace_path));
        if let Some(moved_from) = target.file.moved_from.as_deref() {
            target_paths.push(git_relative_path(repo_root, moved_from));
        }
    }
    target_paths.sort();
    target_paths.dedup();
    let before = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::Before,
        &timestamp,
        &before_state,
        &target_paths,
    )?;
    let targets = match context.store.revert_opened_files(
        &context.repo_root,
        &paths,
        changelist,
        all,
        &timestamp,
    ) {
        Ok(targets) => targets,
        Err(error) => {
            cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
            return Err(CliCommandError::Failed(error.to_string()));
        }
    };
    let after_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let after = capture_revert_snapshot(
        &context,
        &event_id,
        SnapshotLabel::After,
        &timestamp,
        &after_state,
        &target_paths,
    )?;
    if targets.is_empty() {
        cleanup_history_snapshot(Path::new(&before.file)).map_err(CliCommandError::Failed)?;
        cleanup_history_snapshot(Path::new(&after.file)).map_err(CliCommandError::Failed)?;
    } else {
        let retention = read_undo_retention(context.store.workspace_root())
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        record_successful_mutation_with_retention(
            context.store.undo_history_path(),
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
            UndoOperation {
                extra: BTreeMap::new(),
                event_id,
                command: "revert".to_owned(),
                argv: args.to_vec(),
                worktree: context.worktree.clone(),
                status: UndoStatus::Ok,
                recorded_at: timestamp.clone(),
                before,
                after,
                worktree_extra: Some(json!(target_paths)),
                stash: None,
            },
            &timestamp,
            retention,
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    let records = targets
        .into_iter()
        .map(|target| {
            json!({
                "path": state_relative_path(repo_root, &target.target.file.workspace_path),
                "action": "reverted",
                "cl": target.target.changelist,
                "was": target.target.file.action,
            })
        })
        .collect::<Vec<_>>();
    Ok(json!(records))
}

pub(crate) fn revert_file_chunk_journaled(
    repo_root: &Path,
    rel: &str,
    expected_new: &str,
    patched: &str,
) -> Result<(), String> {
    let argv = vec!["revert".to_owned(), rel.to_owned()];
    let mut diagnostics = Vec::new();
    let mut journal = RuntimeJournalCapture::start_with_repository(
        repo_root,
        None,
        &argv,
        Instant::now(),
        &mut diagnostics,
    );
    let event_id = journal
        .as_ref()
        .map(|session| session.event_id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let outcome: Result<(), String> = (|| {
        let context = workspace_context(repo_root).map_err(|error| error.message())?;
        let timestamp = timestamp_now().map_err(|error| error.message())?;
        reconcile_auto_discovered_files_with_lock(&context, &timestamp)
            .map_err(|error| error.to_string())?;
        let before_state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| error.to_string())?;
        reject_native_typed_ownership(&before_state, true).map_err(|error| error.message())?;

        let full_path = context.repo_root.join(rel);
        let target_paths = vec![git_relative_path(&context.repo_root, rel)];

        let lock =
            crate::locks::LockGuard::acquire(context.store.lock_path()).map_err(|error| {
                format!("soda: cannot acquire workspace lock for chunk revert: {error}")
            })?;
        let live_text = match fs::read(&full_path) {
            Ok(bytes) => String::from_utf8(bytes)
                .map_err(|_| format!("soda: cannot revert chunk in non-UTF-8 file {rel}."))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(format!("soda: failed reading {rel}: {error}")),
        };
        if live_text != expected_new {
            return Err(
                "soda: file changed on disk before chunk revert. Refresh and retry.".to_owned(),
            );
        }

        let before = capture_revert_snapshot(
            &context,
            &event_id,
            SnapshotLabel::Before,
            &timestamp,
            &before_state,
            &target_paths,
        )
        .map_err(|error| error.message())?;

        if let Err(error) = crate::sidecar::write_bytes_atomic(&full_path, patched.as_bytes()) {
            let _ = cleanup_history_snapshot(Path::new(&before.file));
            return Err(format!(
                "soda: failed writing chunk revert to {rel}: {error}"
            ));
        }
        drop(lock);

        let after_state = context
            .store
            .read(timestamp.clone())
            .map_err(|error| error.to_string())?;
        let after = capture_revert_snapshot(
            &context,
            &event_id,
            SnapshotLabel::After,
            &timestamp,
            &after_state,
            &target_paths,
        )
        .map_err(|error| error.message())?;
        let retention = read_undo_retention(context.store.workspace_root())
            .map_err(|error| error.to_string())?;
        record_successful_mutation_with_retention(
            context.store.undo_history_path(),
            context.store.undo_lock_path(),
            context.store.undo_snapshot_root(),
            UndoOperation {
                extra: BTreeMap::new(),
                event_id: event_id.clone(),
                command: "revert".to_owned(),
                argv: argv.clone(),
                worktree: context.worktree.clone(),
                status: UndoStatus::Ok,
                recorded_at: timestamp.clone(),
                before,
                after,
                worktree_extra: Some(json!(target_paths)),
                stash: None,
            },
            &timestamp,
            retention,
        )
        .map_err(|error| error.to_string())?;
        Ok(())
    })();

    if let Some(session) = journal.as_mut() {
        if outcome.is_ok() {
            session.undo.eligible = Some(true);
            session.undo.reason = None;
        }
    }
    if let Some(session) = journal {
        let output = match &outcome {
            Ok(()) => CliOutput {
                exit_code: SUCCESS_EXIT_CODE,
                stdout: json!({
                    "ok": true,
                    "data": [{ "path": rel, "action": "reverted" }]
                })
                .to_string(),
                stderr: String::new(),
            },
            Err(error) => CliOutput {
                exit_code: COMMAND_ERROR_EXIT_CODE,
                stdout: json!({
                    "ok": false,
                    "error": error
                })
                .to_string(),
                stderr: String::new(),
            },
        };
        let _ = session.finish(&output, &[]);
    }
    outcome
}

fn parse_history_move_args(
    args: &[String],
    direction: HistoryDirection,
) -> Result<(String, bool), CliCommandError> {
    let command = match direction {
        HistoryDirection::Undo => "undo",
        HistoryDirection::Redo => "redo",
    };
    let usage = format!("usage: {command} <eventId> [-n]");
    let mut event_id = None;
    let mut dry_run = false;
    for argument in args {
        match argument.as_str() {
            "-n" if !dry_run => dry_run = true,
            "-n" => return Err(CliCommandError::Invalid(usage)),
            argument if argument.starts_with('-') => {
                return Err(CliCommandError::Invalid(usage));
            }
            argument if event_id.is_none() => event_id = Some(argument.to_owned()),
            _ => return Err(CliCommandError::Invalid(usage)),
        }
    }
    event_id
        .filter(|event_id| !event_id.is_empty())
        .map(|event_id| (event_id, dry_run))
        .ok_or(CliCommandError::Invalid(usage))
}

fn capture_history_snapshot(
    context: &WorkspaceContext,
    pending: &PendingState,
    snapshot_dir: &Path,
    recorded_at: &str,
    worktree_paths: Option<&[String]>,
) -> Result<UndoSnapshotRef, String> {
    let repository_info = context.repository.info();
    let sidequests_json = match context
        .profile_dir
        .as_ref()
        .map_err(|error| error.to_string())?
    {
        Some(profile_dir) => {
            let sidequests_path = profile_dir.join("sidequests.json");
            read_scoped_sidequests(&sidequests_path, &context.repo_root)
                .map_err(|error| error.to_string())?
        }
        None => Vec::new(),
    };
    let input = SnapshotCaptureInput {
        workspace_root: &context.store.workspace_root(),
        repo_root: &context.repo_root,
        worktree: &context.worktree,
        head: repository_info.head.as_deref(),
        ref_name: repository_info.head_name.as_deref(),
        created_at: recorded_at,
        pending,
        sidequests_json: &sidequests_json,
        state_info: None,
    };
    let manifest = match worktree_paths {
        Some(paths) => capture_snapshot_scoped(snapshot_dir, &input, paths),
        None => capture_snapshot(snapshot_dir, &input),
    }
    .map_err(|error| error.to_string())?;
    let rel = snapshot_dir
        .file_name()
        .ok_or_else(|| {
            format!(
                "undo snapshot path has no event component: {}",
                snapshot_dir.display()
            )
        })?
        .to_string_lossy()
        .into_owned();
    Ok(UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel,
        state_hash: manifest.state_hash,
    })
}

fn cleanup_history_snapshot(snapshot_dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(snapshot_dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "could not remove temporary undo snapshot {}: {error}",
            snapshot_dir.display()
        )),
    }
}

fn history_move_output(
    direction: HistoryDirection,
    operation: &UndoOperation,
    dry_run: bool,
    would_stash_workspace_changes: bool,
    restored_workspace_changes: Option<String>,
) -> Value {
    let common = json!({
        "eventId": operation.event_id,
        "command": operation.command,
        "status": operation.status,
        "worktree": operation.worktree,
        "dryRun": dry_run,
        "wouldStashWorkspaceChanges": would_stash_workspace_changes,
    });
    match direction {
        HistoryDirection::Undo => {
            let mut output = common;
            output["stashedWorkspaceChanges"] = operation
                .stash
                .as_ref()
                .map(|_| Value::String("snapshot".to_owned()))
                .unwrap_or(Value::Null);
            output["redoneBy"] = Value::String("sd redo".to_owned());
            output
        }
        HistoryDirection::Redo => {
            let mut output = common;
            output["restoredWorkspaceChanges"] = restored_workspace_changes
                .map(|_| Value::String("snapshot".to_owned()))
                .unwrap_or(Value::Null);
            output["undoneBy"] = Value::String("sd undo".to_owned());
            output
        }
    }
}

fn preserves_unscoped_revert_worktree(operation: &UndoOperation) -> bool {
    if !matches!(operation.command.as_str(), "revert" | "move") {
        return false;
    }
    let Ok(before) = read_snapshot_manifest(&operation.before.file) else {
        return false;
    };
    let Ok(after) = read_snapshot_manifest(&operation.after.file) else {
        return false;
    };
    let before_paths = before
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .chain(before.deleted_worktree_files)
        .collect::<BTreeSet<_>>();
    let after_paths = after
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .chain(after.deleted_worktree_files)
        .collect::<BTreeSet<_>>();
    !before_paths.is_empty() && before_paths == after_paths
}

fn run_history_move(
    args: &[String],
    repo_root: &Path,
    direction: HistoryDirection,
) -> Result<Value, CliCommandError> {
    let (event_id, dry_run) = parse_history_move_args(args, direction)?;
    let context = workspace_context(repo_root)?;
    let history_path = context.store.undo_history_path();
    let history =
        read_history(&history_path).map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let plan = prepare_history_restore(&history, direction, &event_id)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    assert_snapshot_ownership_supported(Path::new(&source_snapshot.file), &manifest)
        .map_err(CliCommandError::Failed)?;
    let timestamp = timestamp_now()?;
    let pending = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let expected_state_hash = match direction {
        HistoryDirection::Undo => &plan.operation.after.state_hash,
        HistoryDirection::Redo => &plan.operation.before.state_hash,
    };
    let source_snapshot = match direction {
        HistoryDirection::Undo => &plan.operation.after,
        HistoryDirection::Redo => &plan.operation.before,
    };
    let source_manifest = read_snapshot_manifest(Path::new(&source_snapshot.file))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let source_worktree_paths = source_manifest
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let mut source_worktree_paths = source_worktree_paths;
    source_worktree_paths.extend(source_manifest.deleted_worktree_files.iter().cloned());
    source_worktree_paths.sort();
    source_worktree_paths.dedup();
    let preserve_unscoped_worktree = preserves_unscoped_revert_worktree(&plan.operation);
    let current_snapshot_dir = if dry_run {
        std::env::temp_dir().join(format!("soda-rs-history-preview-{}", Uuid::new_v4()))
    } else {
        validate_event_id(&event_id).map_err(|error| CliCommandError::Failed(error.to_string()))?;
        context
            .store
            .undo_snapshot_root()
            .join(format!("{event_id}-current-{}", Uuid::new_v4()))
    };
    let current_snapshot_path = current_snapshot_dir.clone();
    let current_snapshot = match capture_history_snapshot(
        &context,
        &pending,
        &current_snapshot_dir,
        &timestamp,
        preserve_unscoped_worktree.then_some(source_worktree_paths.as_slice()),
    ) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let cleanup = cleanup_history_snapshot(&current_snapshot_dir);
            return Err(CliCommandError::Failed(match cleanup {
                Ok(()) => error,
                Err(cleanup_error) => format!("{error}; {cleanup_error}"),
            }));
        }
    };
    let current_state_hash = current_snapshot.state_hash.clone();
    let drifted = current_state_hash != *expected_state_hash;

    if dry_run {
        cleanup_history_snapshot(&current_snapshot_dir).map_err(CliCommandError::Failed)?;
        return Ok(history_move_output(
            direction,
            &plan.operation,
            true,
            drifted,
            None,
        ));
    }

    if !drifted {
        cleanup_history_snapshot(&current_snapshot_path).map_err(CliCommandError::Failed)?;
    }
    let current_snapshot = drifted.then_some(current_snapshot);
    let transaction = match begin_history_restore_with_drift(
        &history_path,
        context.store.undo_lock_path(),
        direction,
        &event_id,
        &current_state_hash,
        current_snapshot,
    ) {
        Ok(transaction) => transaction,
        Err(error) => {
            let error = error.to_string();
            if let Err(cleanup_error) = cleanup_history_snapshot(&current_snapshot_path) {
                return Err(CliCommandError::Failed(format!("{error}; {cleanup_error}")));
            }
            return Err(CliCommandError::Failed(error));
        }
    };
    let restored_workspace_changes = if direction == HistoryDirection::Redo {
        plan.operation.stash.as_ref().map(|stash| stash.rel.clone())
    } else {
        None
    };
    let target_worktree_paths = transaction
        .plan()
        .manifest
        .worktree_files
        .iter()
        .filter_map(|reference| reference.rel.strip_prefix("worktree/"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let pending_for_restore = prepare_pending_for_history_restore(
        &pending,
        &context.repo_root,
        &source_worktree_paths,
        &target_worktree_paths,
    );
    let snapshot_dir = transaction.plan().snapshot_dir.clone();
    let workspace_root = context.store.workspace_root();
    let sidequests_path = context
        .profile_dir
        .as_ref()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let sidequests_path = sidequests_path
        .as_ref()
        .map(|profile_dir| profile_dir.join("sidequests.json"));
    let input = SnapshotRestoreInput {
        snapshot_dir: &snapshot_dir,
        workspace_root: &workspace_root,
        repo_root: &context.repo_root,
        pending: &pending_for_restore,
        sidequests_path: sidequests_path.as_deref(),
    };

    let (_, operation) =
        restore_history_transaction_with_options(transaction, &input, preserve_unscoped_worktree)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(history_move_output(
        direction,
        &operation,
        false,
        false,
        restored_workspace_changes,
    ))
}

fn capture_revert_snapshot(
    context: &WorkspaceContext,
    event_id: &str,
    label: SnapshotLabel,
    recorded_at: &str,
    pending: &PendingState,
    worktree_paths: &[String],
) -> Result<UndoSnapshotRef, CliCommandError> {
    let snapshot_dir = snapshot_path(context.store.workspace_root(), event_id, label)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let workspace_root = context.store.workspace_root();
    let repository_info = context.repository.info();
    let sidequests_json = match context
        .profile_dir
        .as_ref()
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
    {
        Some(profile_dir) => {
            let sidequests_path = profile_dir.join("sidequests.json");
            read_scoped_sidequests(&sidequests_path, &context.repo_root)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
        }
        None => Vec::new(),
    };
    let manifest = capture_snapshot_scoped(
        &snapshot_dir,
        &SnapshotCaptureInput {
            workspace_root: &workspace_root,
            repo_root: &context.repo_root,
            worktree: &context.worktree,
            head: repository_info.head.as_deref(),
            ref_name: repository_info.head_name.as_deref(),
            created_at: recorded_at,
            pending,
            sidequests_json: &sidequests_json,
            state_info: None,
        },
        worktree_paths,
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let rel = snapshot_dir
        .file_name()
        .ok_or_else(|| {
            CliCommandError::Failed(format!(
                "undo snapshot path has no event component: {}",
                snapshot_dir.display()
            ))
        })?
        .to_string_lossy()
        .into_owned();
    Ok(UndoSnapshotRef {
        file: snapshot_dir.to_string_lossy().into_owned(),
        rel,
        state_hash: manifest.state_hash,
    })
}

fn looks_like_revision(candidate: &str) -> bool {
    let trimmed = candidate.trim();
    trimmed.eq_ignore_ascii_case("HEAD")
        || trimmed.eq_ignore_ascii_case("FETCH_HEAD")
        || trimmed.eq_ignore_ascii_case("ORIG_HEAD")
        || trimmed.eq_ignore_ascii_case("MERGE_HEAD")
        || trimmed.starts_with("refs/")
        || trimmed.contains('^')
        || trimmed.contains('~')
        || trimmed.contains(':')
        || trimmed.contains('@')
        || (trimmed.len() >= 4
            && trimmed.len() <= 64
            && trimmed
                .chars()
                .all(|character| character.is_ascii_hexdigit()))
}

fn run_reference_transaction_phase(
    repo_root: &Path,
    phase: &str,
    old_oid: &str,
    new_oid: &str,
    reference: &str,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(), String> {
    let result = crate::hook_protocol::run_guard_hook_result(
        repo_root,
        "reference-transaction",
        [phase.to_owned()],
        format!("{old_oid} {new_oid} {reference}\n").into_bytes(),
    );
    let Some(result) = result else {
        return Ok(());
    };
    hook_journal.push(result.journal_entry());
    if result.guard_succeeded() {
        Ok(())
    } else {
        Err(format!(
            "reference-transaction {phase} phase failed: {}",
            crate::hook_protocol::format_hook_failure(&result)
        ))
    }
}

fn reference_transaction_failure_with_abort(
    repo_root: &Path,
    old_oid: &str,
    new_oid: &str,
    reference: &str,
    error: String,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> String {
    match run_reference_transaction_phase(
        repo_root,
        "aborted",
        old_oid,
        new_oid,
        reference,
        hook_journal,
    ) {
        Ok(()) => error,
        Err(aborted_error) => format!("{error}; {aborted_error}"),
    }
}

fn reconcile_auto_discovered_submit_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files_forced(context, state, timestamp, &BTreeSet::new())
}

fn reconcile_auto_discovered_submit_files_forced(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<(), CliCommandError> {
    let repository = context.repository.native_repository();
    let mut options = StatusOptions::new();
    options.include_untracked(true).recurse_untracked_dirs(true);
    let statuses = repository.statuses(Some(&mut options)).map_err(|error| {
        CliCommandError::Failed(format!("could not read worktree status: {error}"))
    })?;
    let head_tree = repository.head().and_then(|head| head.peel_to_tree()).ok();
    let mut moved_from_paths = BTreeSet::new();
    for changelist in state.changelists.values() {
        for file in &changelist.files {
            if file.action == "move" {
                if let Some(moved_from) = file.moved_from.as_deref() {
                    moved_from_paths.insert(normalize_workspace_path(moved_from));
                }
            }
        }
    }
    let mut discovered = Vec::new();

    for entry in statuses.iter() {
        let raw_path = entry.path().map_err(|error| {
            CliCommandError::Failed(format!("could not read Git worktree path: {error}"))
        })?;
        let workspace_path = raw_path.replace('\\', "/");
        let normalized_path = normalize_workspace_path(&workspace_path);
        if normalized_path == ".sd" || normalized_path.starts_with(".sd/") {
            continue;
        }
        if moved_from_paths.contains(&normalized_path) {
            continue;
        }
        let status = if forced_paths.contains(&normalized_path) {
            let mut forced = entry.status();
            if !forced.intersects(
                Status::WT_MODIFIED
                    | Status::WT_NEW
                    | Status::WT_DELETED
                    | Status::WT_RENAMED
                    | Status::WT_TYPECHANGE,
            ) {
                forced.insert(Status::WT_MODIFIED);
            }
            forced
        } else {
            context
                .repository
                .normalize_worktree_status(Path::new(&workspace_path), entry.status())
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
        };
        if !status.intersects(
            Status::WT_NEW
                | Status::WT_MODIFIED
                | Status::WT_DELETED
                | Status::WT_RENAMED
                | Status::WT_TYPECHANGE,
        ) {
            continue;
        }
        if state.changelists[DEFAULT_CHANGELIST]
            .files
            .iter()
            .any(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
        {
            continue;
        }

        let named_files = state
            .changelists
            .iter()
            .filter(|(name, _)| name.as_str() != DEFAULT_CHANGELIST)
            .flat_map(|(_, changelist)| changelist.files.iter())
            .filter(|file| normalize_workspace_path(&file.workspace_path) == normalized_path)
            .collect::<Vec<_>>();
        let action = if status.contains(Status::WT_RENAMED) {
            "move"
        } else if status.contains(Status::WT_NEW) {
            "add"
        } else if status.contains(Status::WT_DELETED) {
            "delete"
        } else {
            "edit"
        };
        if !named_files.is_empty() {
            let head = context
                .repository
                .read_head_worktree_form(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let work = context
                .repository
                .read_worktree_bytes(Path::new(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if !named_files.iter().any(|file| {
                crate::workspace_ops::file_has_visible_chunks_for_changelist(
                    state,
                    DEFAULT_CHANGELIST,
                    file,
                    head.as_deref(),
                    work.as_deref(),
                )
            }) {
                continue;
            }
        }

        let file_type = if action == "delete" {
            "text".to_owned()
        } else {
            classify_workspace_file(context.repo_root.join(&workspace_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .as_str()
                .to_owned()
        };
        let have_rev = if action == "add" {
            "0".to_owned()
        } else {
            head_tree
                .as_ref()
                .and_then(|tree| tree.get_path(Path::new(&workspace_path)).ok())
                .map(|entry| entry.id().to_string())
                .unwrap_or_else(|| "head".to_owned())
        };
        let depot_path = named_files
            .first()
            .map(|file| file.depot_path.clone())
            .unwrap_or_else(|| format!("//depot/{normalized_path}"));
        discovered.push(OpenedFile {
            workspace_path,
            depot_path,
            action: action.to_owned(),
            file_type,
            have_rev,
            opened_at: timestamp.to_owned(),
            auto: Some(true),
            moved_from: None,
        });
    }

    if !discovered.is_empty() {
        let default = state
            .changelists
            .get_mut(DEFAULT_CHANGELIST)
            .ok_or_else(|| {
                CliCommandError::Failed("default changelist does not exist".to_owned())
            })?;
        default.files.extend(discovered);
        default.updated_at = timestamp.to_owned();
    }
    Ok(())
}

pub(crate) fn reconcile_auto_discovered_files(
    context: &WorkspaceContext,
    state: &mut PendingState,
    timestamp: &str,
) -> Result<(), CliCommandError> {
    reconcile_auto_discovered_submit_files(context, state, timestamp)
}

pub(crate) fn reconcile_auto_discovered_files_with_lock(
    context: &WorkspaceContext,
    timestamp: &str,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    reconcile_auto_discovered_files_with_forced_lock(context, timestamp, &BTreeSet::new())
}

pub(crate) fn reconcile_auto_discovered_files_with_forced_lock(
    context: &WorkspaceContext,
    timestamp: &str,
    forced_paths: &BTreeSet<String>,
) -> Result<(), crate::workspace_store::WorkspaceStoreError> {
    context.store.with_pending_lock(timestamp, |state| {
        reconcile_auto_discovered_submit_files_forced(context, state, timestamp, forced_paths)
            .map_err(|error| {
                crate::workspace_store::WorkspaceStoreError::Reconcile(error.message())
            })
    })
}

fn run_submit(
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, CliCommandError> {
    reject_native_typed_ownership_before_context(repo_root, true)?;
    let mut changelist = DEFAULT_CHANGELIST;
    let mut description = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-c" => {
                index += 1;
                let Some(name) = args.get(index) else {
                    return Err(CliCommandError::Invalid(
                        "usage: submit [-c <changelist>] [-d <description>]".to_owned(),
                    ));
                };
                changelist = name;
            }
            "-d" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(CliCommandError::Invalid(
                        "usage: submit [-c <changelist>] [-d <description>]".to_owned(),
                    ));
                };
                description = Some(value.as_str());
            }
            _ => {
                return Err(CliCommandError::Invalid(
                    "usage: submit [-c <changelist>] [-d <description>]".to_owned(),
                ));
            }
        }
        index += 1;
    }

    let context =
        crate::workspace_init::cli_workspace_for_transaction_recovery(repo_root, timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let repo_root = context.repo_root.as_path();
    let timestamp = timestamp_now()?;
    let guard_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reject_native_typed_ownership(&guard_state, true)?;
    let merge_paths = WorkspacePaths::new(context.store.workspace_root());
    let unsubmit_path = context.store.unsubmit_transaction_path();
    if unsubmit_path.exists() {
        match crate::unsubmit::validate_restart_transaction(&context.repository, &unsubmit_path)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
        {
            crate::unsubmit::UnsubmitTransactionState::Active => {
                return Err(CliCommandError::Failed(
                    "an unsubmit transaction is in progress; resume it with 'sd unsubmit'"
                        .to_owned(),
                ));
            }
            crate::unsubmit::UnsubmitTransactionState::Complete
            | crate::unsubmit::UnsubmitTransactionState::Missing => {}
        }
    }
    if merge_paths
        .merge_transaction_path(&context.worktree)
        .exists()
    {
        return crate::merge::continue_from_submit(&context).map_err(|error| {
            CliCommandError::Failed(format!("could not finalize merge during submit: {error}"))
        });
    }
    crate::merge::assert_no_active_merge(&context)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let event_id = journal_event_id
        .map(str::to_owned)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let mut submitted_commit = None;
    let submit_result = context
        .store
        .with_submit_lock(&timestamp, |state, submit| {
            reject_native_typed_ownership(state, true)?;
            if changelist == DEFAULT_CHANGELIST {
                reconcile_auto_discovered_submit_files(&context, state, &timestamp)?;
            }
            canonicalize_submit_paths(&context, state, changelist)?;
            let targets = crate::workspace_ops::select_submit_targets(state, changelist)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let message = match description {
                Some(value)
                    if !value.trim().is_empty()
                        && !value.eq_ignore_ascii_case(DEFAULT_CHANGELIST) =>
                {
                    value.to_owned()
                }
                Some(_) if changelist == DEFAULT_CHANGELIST => {
                    return Err(CliCommandError::Failed(
                        "submitting the default changelist requires a real description".to_owned(),
                    ));
                }
                Some(value) => value.to_owned(),
                None if changelist == DEFAULT_CHANGELIST => {
                    return Err(CliCommandError::Failed(
                        "submitting the default changelist requires a real description".to_owned(),
                    ));
                }
                None => state
                    .changelists
                    .get(changelist)
                    .map(|value| value.description.clone())
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| format!("Submitted from soda CL {changelist}")),
            };
            let staged = crate::workspace_ops::staged_opened_files_from_repository(
                state,
                &context.repository,
                Some(changelist),
            )
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if let Some(opened) = staged
                .iter()
                .find(|opened| opened.file.action != "delete")
            {
                return Err(CliCommandError::FailedWithHint {
                    error: format!(
                        "{} - has staged changes in the git index.",
                        opened.file.depot_path
                    ),
                    hint: "Inspect staged content before changing the index; sd doctor fix preserves staged changes. Soda submits changelists, not Git staging.",
                });
            }
            let submitted_depot_paths = targets
                .iter()
                .map(|target| target.file.depot_path.clone())
                .collect::<Vec<_>>();
            submit
                .assert_submit_allowed(&submitted_depot_paths)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let mut paths = Vec::with_capacity(targets.len() * 2);
            for target in &targets {
                paths.push(git_relative_path(repo_root, &target.file.workspace_path));
                if target.file.action == "move" {
                    if let Some(moved_from) = target.file.moved_from.as_deref() {
                        paths.push(git_relative_path(repo_root, moved_from));
                    }
                }
            }
            let pending_paths = targets
                .iter()
                .map(|target| target.file.workspace_path.clone())
                .collect::<Vec<_>>();
            for target in &targets {
                if let Some(checkpoint) = state
                    .ownership
                    .as_ref()
                    .and_then(|ownership| ownership.get(&target.file.depot_path))
                {
                    let head_path = PathBuf::from(git_relative_path(
                        repo_root,
                        target.file.head_workspace_path(),
                    ));
                    let work_path = PathBuf::from(git_relative_path(
                        repo_root,
                        &target.file.workspace_path,
                    ));
                    let head_form = context
                        .repository
                        .read_head_worktree_form(&head_path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file has no HEAD version for typed ownership submit: {}",
                                target.file.workspace_path
                            ))
                        })?;
                    let worktree = context
                        .repository
                        .read_worktree_bytes(&work_path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file is missing: {}",
                                target.file.workspace_path
                            ))
                        })?;
                    let regions = crate::chunks::resolve_typed_ownership_regions(
                        checkpoint,
                        &head_form,
                        &worktree,
                    )
                    .map_err(|error| {
                        CliCommandError::Failed(format!(
                            "unsupported typed text regions for {}: {error}",
                            target.file.depot_path
                        ))
                    })?;
                    if regions.iter().any(|region| {
                        matches!(
                            region,
                            crate::chunks::Region::Edit { cl, .. } if cl != changelist
                        )
                    }) {
                        return Err(CliCommandError::Failed(format!(
                            "unsupported typed text regions for {}: native submit cannot yet consume a checkpoint with edits owned by another changelist",
                            target.file.depot_path
                        )));
                    }
                }
            }
            let has_committed_head = context
                .repository
                .optional_head_commit()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .is_some();
            let already_at_head = has_committed_head && targets.iter().try_fold(
                true,
                |all_match, target| {
                    let target_rel = git_relative_path(repo_root, &target.file.workspace_path);
                    let path = Path::new(&target_rel);
                    let head_bytes = context
                        .repository
                        .read_head_worktree_form(path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        ;
                    let worktree_bytes = context
                        .repository
                        .read_worktree_bytes(path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let matches_head = match target.file.action.as_str() {
                        "delete" => head_bytes.is_none() && worktree_bytes.is_none(),
                        "move" => {
                            let old_rel = git_relative_path(
                                repo_root,
                                target.file.head_workspace_path(),
                            );
                            let old_in_head = context
                                .repository
                                .read_head_worktree_form(Path::new(&old_rel))
                                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                                .is_some();
                            if old_in_head {
                                false
                            } else {
                                match (&head_bytes, &worktree_bytes) {
                                    (Some(head_bytes), Some(worktree_bytes)) => {
                                        let head_mode = context
                                            .repository
                                            .read_head_file_mode(path)
                                            .map_err(|error| {
                                                CliCommandError::Failed(error.to_string())
                                            })?;
                                        let worktree_mode = context
                                            .repository
                                            .read_worktree_file_mode(path)
                                            .map_err(|error| {
                                                CliCommandError::Failed(error.to_string())
                                            })?;
                                        head_bytes == worktree_bytes && head_mode == worktree_mode
                                    }
                                    _ => false,
                                }
                            }
                        }
                        _ => match (&head_bytes, &worktree_bytes) {
                            (Some(head_bytes), Some(worktree_bytes)) => {
                                let head_mode = context
                                    .repository
                                    .read_head_file_mode(path)
                                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                                let worktree_mode = context
                                    .repository
                                    .read_worktree_file_mode(path)
                                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                                head_bytes == worktree_bytes && head_mode == worktree_mode
                            }
                            _ => false,
                        },
                    };
                    Ok::<bool, CliCommandError>(all_match && matches_head)
                },
            )?;
            if already_at_head {
                crate::workspace_ops::remove_submitted_files_with_consumed_siblings(
                    state,
                    changelist,
                    &pending_paths,
                    &pending_paths,
                    &timestamp,
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                submit
                    .write_pending_under_lock(state)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                return Err(CliCommandError::Failed(
                    "changelist already matches HEAD; closed the pending files without a new commit"
                        .to_owned(),
                ));
            }

            context
                .repository
                .require_commit_allowed()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let pre_commit = crate::hook_protocol::run_guard_hook_result(
                repo_root,
                "pre-commit",
                std::iter::empty::<String>(),
                Vec::new(),
            );
            if let Some(result) = pre_commit {
                hook_journal.push(result.journal_entry());
                if !result.guard_succeeded() {
                    return Err(CliCommandError::Failed(
                        crate::hook_protocol::format_hook_failure(&result),
                    ));
                }
            }

            let head = context
                .repository
                .optional_head_commit()
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let submit_target = crate::stream::submit_target(&context, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            if submit_target.named_stream.is_some() && head.is_none() {
                return Err(CliCommandError::Failed(
                    "named stream submit requires a committed HEAD".to_owned(),
                ));
            }
            let reference = submit_target.reference.as_str();
            let name = context
                .repository
                .config_value("user.name")
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| {
                    CliCommandError::Failed("repository user.name is not configured".to_owned())
                })?;
            let email = context
                .repository
                .config_value("user.email")
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
                .filter(|email| !email.trim().is_empty())
                .ok_or_else(|| {
                    CliCommandError::Failed("repository user.email is not configured".to_owned())
                })?;
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| {
                    CliCommandError::Failed("system clock is before Unix epoch".to_owned())
                })?
                .as_secs() as i64;
            let signature = GitSignature {
                name,
                email,
                timestamp_seconds: seconds,
                offset_minutes: 0,
            };
            let mut changes = Vec::new();
            let mut deleted_paths = Vec::new();
            for target in &targets {
                let path = PathBuf::from(git_relative_path(
                    repo_root,
                    &target.file.workspace_path,
                ));
                if target.file.action == "delete" {
                    deleted_paths.push(path.clone());
                    changes.push(crate::git_engine::GitCommitFile::Delete { path });
                    continue;
                }
                if target.file.action == "move" {
                    let moved_from = target.file.moved_from.as_deref().ok_or_else(|| {
                        CliCommandError::Failed(format!(
                            "moved file is missing movedFrom metadata: {}",
                            target.file.workspace_path
                        ))
                    })?;
                    let old_path = PathBuf::from(git_relative_path(repo_root, moved_from));
                    deleted_paths.push(old_path.clone());
                    changes.push(crate::git_engine::GitCommitFile::Delete { path: old_path });
                }
                let head_path = PathBuf::from(git_relative_path(
                    repo_root,
                    target.file.head_workspace_path(),
                ));
                let contents = if matches!(target.file.action.as_str(), "edit" | "move") {
                    if let Some(checkpoint) = state
                        .ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path))
                    {
                        let head_form = context
                            .repository
                            .read_head_worktree_form(&head_path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file has no HEAD version for typed ownership submit: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let worktree = context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let regions = crate::chunks::resolve_typed_ownership_regions(
                            checkpoint,
                            &head_form,
                            &worktree,
                        )
                        .map_err(|error| {
                            CliCommandError::Failed(format!(
                                "unsupported typed text regions for {}: {error}",
                                target.file.depot_path
                            ))
                        })?;
                        if regions.iter().any(|region| {
                            matches!(
                                region,
                                crate::chunks::Region::Edit { cl, .. } if cl != changelist
                            )
                        }) {
                            return Err(CliCommandError::Failed(format!(
                                "unsupported typed text regions for {}: native submit cannot yet consume a checkpoint with edits owned by another changelist",
                                target.file.depot_path
                            )));
                        }
                        crate::chunks::materialize_cl_blob(&regions, changelist)
                    } else {
                    let assignments = state
                        .chunk_ownership
                        .as_ref()
                        .and_then(|ownership| ownership.get(&target.file.depot_path))
                        .cloned()
                        .unwrap_or_default();
                    if assignments.is_empty() {
                        context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?
                    } else {
                        let head_form = context
                            .repository
                            .read_head_worktree_form(&head_path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file has no HEAD version for chunk submit: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        let worktree = context
                            .repository
                            .read_worktree_bytes(&path)
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?
                            .ok_or_else(|| {
                                CliCommandError::Failed(format!(
                                    "opened file is missing: {}",
                                    target.file.workspace_path
                                ))
                            })?;
                        crate::chunks::materialize_with_ownership(
                            &head_form,
                            &worktree,
                            &assignments,
                            changelist,
                            DEFAULT_CHANGELIST,
                        )
                    }
                    }
                } else {
                    context
                        .repository
                        .read_worktree_bytes(&path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?
                        .ok_or_else(|| {
                            CliCommandError::Failed(format!(
                                "opened file is missing: {}",
                                target.file.workspace_path
                            ))
                        })?
                };
                let mode = match context
                    .repository
                    .read_worktree_file_mode(&path)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?
                {
                    crate::git_engine::GitFileMode::Regular => 0o100644,
                    crate::git_engine::GitFileMode::Executable => 0o100755,
                    _ => {
                        return Err(CliCommandError::Failed(format!(
                            "submit does not support non-regular file: {}",
                            target.file.workspace_path
                        )));
                    }
                };
                let contents = context
                    .repository
                    .clean_worktree_form(&path, &contents)
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                changes.push(crate::git_engine::GitCommitFile::Upsert {
                    path,
                    contents,
                    mode,
                });
            }
            let before_snapshot_path = snapshot_path(
                context.store.workspace_root(),
                &event_id,
                SnapshotLabel::Before,
            )
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let before = capture_history_snapshot(
                &context,
                state,
                &before_snapshot_path,
                &timestamp,
                Some(paths.as_slice()),
            )
            .map_err(CliCommandError::Failed)?;
            let commit = context
                .repository
                .commit_files(&changes, &message, &signature, &signature)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
            let old_oid = head
                .map(|oid| oid.to_string())
                .unwrap_or_else(|| git2::Oid::ZERO_SHA1.to_string());
            let new_oid = commit.to_string();
            if let Err(error) = run_reference_transaction_phase(
                repo_root,
                "prepared",
                &old_oid,
                &new_oid,
                reference,
                hook_journal,
            ) {
                return Err(CliCommandError::Failed(
                    reference_transaction_failure_with_abort(
                        repo_root,
                        &old_oid,
                        &new_oid,
                        reference,
                        error,
                        hook_journal,
                    ),
                ));
            }
            if let Err(error) =
                context
                    .repository
                    .update_reference_cas(reference, commit, head)
            {
                let error = format!("reference-transaction CAS update failed: {error}");
                return Err(CliCommandError::Failed(
                    reference_transaction_failure_with_abort(
                        repo_root,
                        &old_oid,
                        &new_oid,
                        reference,
                        error,
                        hook_journal,
                    ),
                ));
            }
            if submit_target.named_stream.is_none() {
                submitted_commit = Some(commit.to_string());
            } else if let (Some(stream_name), Some(head)) =
                (submit_target.named_stream.as_deref(), head)
            {
                if let Err(error) = crate::stream::record_submitted_head(
                    &context,
                    &timestamp,
                    stream_name,
                    head,
                    commit,
                ) {
                    let message = format!(
                        "could not update current stream {stream_name} after submit: {error}"
                    );
                    return match context
                        .repository
                        .update_reference_cas(reference, head, Some(commit))
                    {
                        Ok(_) => {
                            let message = match context.repository.set_head_detached(head) {
                                Ok(()) => message,
                                Err(rollback_error) => format!(
                                    "{message}; restoring detached HEAD failed: {rollback_error}"
                                ),
                            };
                            Err(CliCommandError::Failed(
                                reference_transaction_failure_with_abort(
                                    repo_root,
                                    &old_oid,
                                    &new_oid,
                                    reference,
                                    message,
                                    hook_journal,
                                ),
                            ))
                        }
                        Err(reference_error) => {
                            let mut message = format!(
                                "{message}; rolling back reference {reference} failed: {reference_error}"
                            );
                            match context.repository.resolve_reference(reference) {
                                Ok(current) if current.target == Some(commit) => {
                                    submitted_commit = Some(commit.to_string());
                                    if let Err(hook_error) = run_reference_transaction_phase(
                                        repo_root,
                                        "committed",
                                        &old_oid,
                                        &new_oid,
                                        reference,
                                        hook_journal,
                                    ) {
                                        message.push_str(&format!("; {hook_error}"));
                                    }
                                }
                                Ok(_) => {
                                    if let Err(hook_error) = run_reference_transaction_phase(
                                        repo_root,
                                        "aborted",
                                        &old_oid,
                                        &new_oid,
                                        reference,
                                        hook_journal,
                                    ) {
                                        message.push_str(&format!("; {hook_error}"));
                                    }
                                }
                                Err(read_error) => {
                                    submitted_commit = Some(commit.to_string());
                                    message.push_str(&format!(
                                        "; reading reference {reference} after rollback failed: {read_error}"
                                    ));
                                }
                            }
                            Err(CliCommandError::Failed(message))
                        }
                    };
                }
                submitted_commit = Some(commit.to_string());
            }
            let mut post_commit_errors = Vec::new();
            let mut index_paths = paths.clone();
            let mut kept_case_paths = Vec::new();
            for path in &deleted_paths {
                let folded = normalize_workspace_path(path.to_str().unwrap_or_default());
                let sibling = context
                    .repository
                    .list_tree(commit)
                    .map_err(|error| error.to_string())
                    .map(|entries| {
                        entries.into_iter().find(|entry| {
                            entry.kind == Some(git2::ObjectType::Blob)
                                && normalize_workspace_path(&entry.path) == folded
                                && entry.path != path.to_str().unwrap_or_default()
                        })
                    });
                match sibling {
                    Ok(Some(entry)) => {
                        index_paths.push(entry.path.clone());
                        kept_case_paths.push(path.clone());
                    }
                    Ok(None) => {}
                    Err(error) => post_commit_errors.push(format!(
                        "could not check retained case path for {}: {error}",
                        path.display()
                    )),
                }
            }
            if let Err(error) =
                synchronize_submitted_index(&context.repository, commit, &index_paths)
            {
                post_commit_errors.push(format!("updating the Git index failed: {error}"));
            }
            if let Err(error) = run_reference_transaction_phase(
                repo_root,
                "committed",
                &old_oid,
                &new_oid,
                reference,
                hook_journal,
            ) {
                post_commit_errors.push(error);
            }
            for path in deleted_paths {
                // Windows has one worktree file for both cases. Keep it when the other case remains.
                if kept_case_paths.iter().any(|kept| kept == &path) {
                    continue;
                }
                let worktree_path = repo_root.join(&path);
                if worktree_path.exists() {
                    fs::remove_file(&worktree_path).map_err(|error| {
                        CliCommandError::Failed(format!(
                            "submitted {commit}, but deleting {} failed: {error}",
                            worktree_path.display()
                        ))
                    })?;
                }
            }
            let consumed_sibling_paths = targets
                .iter()
                .map(|target| {
                    let path = PathBuf::from(git_relative_path(
                        repo_root,
                        &target.file.workspace_path,
                    ));
                    let head_bytes = context
                        .repository
                        .read_head_worktree_form(&path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let worktree_bytes = context
                        .repository
                        .read_worktree_bytes(&path)
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    let consumed = match (&head_bytes, &worktree_bytes) {
                        (None, None) => true,
                        (Some(head_bytes), Some(worktree_bytes)) => head_bytes == worktree_bytes,
                        _ => false,
                    };
                    if consumed {
                        Ok(Some(target.file.workspace_path.clone()))
                    } else {
                        Ok(None)
                    }
                })
                .collect::<Result<Vec<_>, CliCommandError>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            crate::workspace_ops::remove_submitted_files_with_consumed_siblings(
                state,
                changelist,
                &pending_paths,
                &consumed_sibling_paths,
                &timestamp,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but pending cleanup failed: {error}"
                ))
            })?;
            // If a chunk-split moved file still has remaining edits in another changelist,
            // HEAD now contains the destination path and no longer contains moved_from.
            let submitted_move_targets: BTreeSet<String> = targets
                .iter()
                .filter(|target| target.file.action == "move")
                .map(|target| normalize_workspace_path(&target.file.workspace_path))
                .collect();
            if !submitted_move_targets.is_empty() {
                for cl_value in state.changelists.values_mut() {
                    for file in &mut cl_value.files {
                        if file.action == "move"
                            && submitted_move_targets
                                .contains(&normalize_workspace_path(&file.workspace_path))
                        {
                            file.action = "edit".to_owned();
                            file.moved_from = None;
                        }
                    }
                }
            }
            submit.write_pending_under_lock(state).map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but pending cleanup failed: {error}"
                ))
            })?;
            submit
                .record_submitted_head_under_lock(&commit.to_string(), &timestamp)
                .map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but workspace state update failed: {error}"
                    ))
                })?;
            let after_snapshot_path = snapshot_path(
                context.store.workspace_root(),
                &event_id,
                SnapshotLabel::After,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but undo snapshot path creation failed: {error}"
                ))
            })?;
            let after = capture_history_snapshot(
                &context,
                state,
                &after_snapshot_path,
                &timestamp,
                Some(paths.as_slice()),
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but capturing the undo after snapshot failed: {error}"
                ))
            })?;
            let retention =
                read_undo_retention(context.store.workspace_root()).map_err(|error| {
                    CliCommandError::Failed(format!(
                        "submitted {commit}, but reading undo retention failed: {error}"
                    ))
                })?;
            record_successful_mutation_with_retention(
                context.store.undo_history_path(),
                context.store.undo_lock_path(),
                context.store.undo_snapshot_root(),
                UndoOperation {
                    extra: BTreeMap::new(),
                    event_id: event_id.clone(),
                    command: "submit".to_owned(),
                    argv: args.to_vec(),
                    worktree: context.worktree.clone(),
                    status: UndoStatus::Ok,
                    recorded_at: timestamp.clone(),
                    before,
                    after,
                    worktree_extra: None,
                    stash: None,
                },
                &timestamp,
                retention,
            )
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "submitted {commit}, but recording undo history failed: {error}"
                ))
            })?;
            if !post_commit_errors.is_empty() {
                return Err(CliCommandError::Failed(format!(
                    "submitted {commit}, but {}",
                    post_commit_errors.join("; ")
                )));
            }

            Ok(json!([{
                "submittedChange": commit.to_string(),
                "commit": commit.to_string(),
            }]))
        })
        .map_err(|error| map_submit_lock_error(submitted_commit.as_deref(), error))?;
    submit_result
}

fn synchronize_submitted_index(
    repository: &crate::git_engine::GitRepository,
    commit: git2::Oid,
    paths: &[String],
) -> Result<(), String> {
    // Update only submitted paths so unrelated staged index entries are preserved.
    let mut updates = Vec::with_capacity(paths.len());
    for path in paths {
        let path = Path::new(path);
        let file_mode = repository
            .read_file_mode_at(commit, path)
            .map_err(|error| error.to_string())?;
        let index_mode = match file_mode {
            crate::git_engine::GitFileMode::Missing => {
                updates.push((path.to_path_buf(), None));
                continue;
            }
            crate::git_engine::GitFileMode::Regular => 0o100644,
            crate::git_engine::GitFileMode::Executable => 0o100755,
            mode => {
                return Err(format!(
                    "unsupported committed file mode for {}: {mode:?}",
                    path.display()
                ));
            }
        };
        let blob = repository
            .lookup_blob_at(commit, path)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("committed path {} has no blob", path.display()))?;
        updates.push((path.to_path_buf(), Some((index_mode, blob))));
    }
    repository
        .synchronize_cacheinfo(&updates)
        .map_err(|error| error.to_string())
}

fn map_submit_lock_error(
    submitted_commit: Option<&str>,
    error: WorkspaceStoreError,
) -> CliCommandError {
    match (submitted_commit, error) {
        (Some(commit), WorkspaceStoreError::LockRelease(error)) => CliCommandError::Failed(
            format!("submitted {commit}, but releasing the submit lock failed: {error}"),
        ),
        (Some(commit), WorkspaceStoreError::LockCompromised(error)) => CliCommandError::Failed(
            format!("submitted {commit}, but releasing the submit lock failed: {error}"),
        ),
        (_, error) => CliCommandError::Failed(error.to_string()),
    }
}

const DEFAULT_JOURNAL_LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum JournalQuery {
    List,
    Detail,
    Undoable,
    Redoable,
}

#[derive(Debug)]
struct JournalOptions {
    query: JournalQuery,
    event_id: Option<String>,
    limit: usize,
    since: Option<IsoTimestamp>,
    command: Option<String>,
    status: Option<JournalStatus>,
}

#[derive(Debug, Default)]
struct JournalOperation {
    event_id: String,
    command: Option<String>,
    argv: Option<Vec<String>>,
    worktree: Option<String>,
    started_at: Option<String>,
    ended_at: Option<String>,
    status: Option<JournalStatus>,
    exit_code: Option<i32>,
    duration_ms: Option<u64>,
    error_message: Option<String>,
    error: Option<crate::journal::ErrorMetadata>,
    output_preview: Option<String>,
    recovery: Option<crate::journal::RecoveryMetadata>,
    lifecycle_hooks: Option<crate::journal::LifecycleHooks>,
    undo: Option<crate::journal::UndoMetadata>,
}

fn run_journal(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let options = parse_journal_options(args)?;
    let context = workspace_context(repo_root)?;
    let history = crate::undo::read_history(context.store.undo_history_path())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let read = crate::journal::read_records(context.store.journal_dir(), isize::MAX);
    if let Some(error) = read.io_error {
        return Err(CliCommandError::Failed(format!(
            "could not read journal: {error}"
        )));
    }

    let undo_ids = history
        .undo
        .iter()
        .map(|operation| operation.event_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let redo_ids = history
        .redo
        .iter()
        .map(|operation| operation.event_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let operations = journal_operations(read.records);
    if options.query == JournalQuery::Detail {
        let event_id = match options.event_id.as_deref() {
            Some(event_id) => event_id,
            None => {
                return Err(CliCommandError::Invalid(
                    "journal detail event is required".to_owned(),
                ));
            }
        };
        let operation = operations
            .into_iter()
            .find(|operation| operation.event_id.as_str() == event_id)
            .map(|operation| {
                let metadata_undoable = operation
                    .undo
                    .as_ref()
                    .and_then(|undo| undo.eligible)
                    .unwrap_or(false);
                let undoable = undo_ids.contains(operation.event_id.as_str()) || metadata_undoable;
                let redoable = redo_ids.contains(operation.event_id.as_str());
                render_journal_operation(operation, undoable, redoable)
            });
        return Ok(json!({
            "eventId": event_id,
            "operation": operation,
        }));
    }
    if options.limit == 0 {
        return Ok(json!({
            "count": 0,
            "operations": [],
        }));
    }
    let mut result = Vec::new();
    for operation in operations {
        let metadata_undoable = operation
            .undo
            .as_ref()
            .and_then(|undo| undo.eligible)
            .unwrap_or(false);
        let undoable = undo_ids.contains(operation.event_id.as_str()) || metadata_undoable;
        let redoable = redo_ids.contains(operation.event_id.as_str());
        if options.query == JournalQuery::Undoable && !undoable {
            continue;
        }
        if options.query == JournalQuery::Redoable && !redoable {
            continue;
        }
        let recorded_at = operation
            .ended_at
            .as_deref()
            .or(operation.started_at.as_deref());
        if let Some(since) = options.since {
            let Some(recorded_at) = recorded_at else {
                continue;
            };
            if parse_recorded_timestamp(recorded_at).is_none_or(|recorded| recorded < since) {
                continue;
            }
        }
        if options
            .command
            .as_deref()
            .is_some_and(|command| operation.command.as_deref() != Some(command))
        {
            continue;
        }
        if options
            .status
            .as_ref()
            .is_some_and(|status| operation.status.as_ref() != Some(status))
        {
            continue;
        }
        result.push(render_journal_operation(operation, undoable, redoable));
        if result.len() >= options.limit {
            break;
        }
    }
    Ok(json!({
        "count": result.len(),
        "operations": result,
    }))
}

fn parse_journal_options(args: &[String]) -> Result<JournalOptions, CliCommandError> {
    let mut query = JournalQuery::List;
    let mut event_id = None;
    let mut limit = DEFAULT_JOURNAL_LIMIT;
    let mut since = None;
    let mut command = None;
    let mut status = None;
    let usage = "usage: journal [event-id|undoable|redoable] [-m <limit>] [-s <timestamp>] [-c <command>] [-t ok|error]";

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-m" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                };
                limit = value.parse::<usize>().map_err(|_| {
                    CliCommandError::Invalid(format!("invalid journal limit '{value}'"))
                })?;
            }
            "-s" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                };
                since =
                    Some(parse_iso_timestamp(value).ok_or_else(|| invalid_iso_timestamp(value))?);
            }
            "-c" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                };
                if value.is_empty() {
                    return Err(CliCommandError::Invalid(
                        "journal command filter must not be empty".to_owned(),
                    ));
                }
                command = Some(value.clone());
            }
            "-t" => {
                index += 1;
                let Some(value) = args.get(index) else {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                };
                status = Some(match value.as_str() {
                    "ok" => JournalStatus::Ok,
                    "error" => JournalStatus::Error,
                    _ => {
                        return Err(CliCommandError::Invalid(
                            "journal status filter must be ok or error".to_owned(),
                        ));
                    }
                });
            }
            "undoable" => {
                if query != JournalQuery::List {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                }
                query = JournalQuery::Undoable;
            }
            "redoable" => {
                if query != JournalQuery::List {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                }
                query = JournalQuery::Redoable;
            }
            value if value.starts_with('-') => {
                return Err(CliCommandError::Invalid(usage.to_owned()));
            }
            value => {
                if query != JournalQuery::List || event_id.is_some() {
                    return Err(CliCommandError::Invalid(usage.to_owned()));
                }
                query = JournalQuery::Detail;
                event_id = Some(value.to_owned());
            }
        }
        index += 1;
    }

    Ok(JournalOptions {
        query,
        event_id,
        limit,
        since,
        command,
        status,
    })
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct IsoTimestamp(i64);

fn invalid_iso_timestamp(value: &str) -> CliCommandError {
    CliCommandError::Invalid(format!("invalid ISO timestamp '{value}'"))
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_i64, |value, digit| {
        value.checked_mul(10)?.checked_add(i64::from(*digit - b'0'))
    })
}

fn parse_recorded_timestamp(value: &str) -> Option<IsoTimestamp> {
    if let Some(timestamp) = parse_iso_timestamp(value) {
        return Some(timestamp);
    }
    if value.as_bytes().iter().all(u8::is_ascii_digit) {
        let millis = value.parse::<i64>().ok()?;
        return Some(IsoTimestamp(millis));
    }
    None
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let adjusted_year = year - i64::from(month <= 2);
    let era = if adjusted_year >= 0 {
        adjusted_year / 400
    } else {
        (adjusted_year - 399) / 400
    };
    let year_of_era = adjusted_year - era * 400;
    let month_of_year = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * month_of_year + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn parse_iso_timestamp(value: &str) -> Option<IsoTimestamp> {
    let bytes = value.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = parse_ascii_digits(&bytes[..4])?;
    let month = parse_ascii_digits(&bytes[5..7])?;
    let day = parse_ascii_digits(&bytes[8..10])?;
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    if bytes.len() == 10 {
        return Some(IsoTimestamp(days_from_civil(year, month, day) * 86_400_000));
    }
    if bytes.len() < 20
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let (mut hour, minute, second) = (
        parse_ascii_digits(&bytes[11..13])?,
        parse_ascii_digits(&bytes[14..16])?,
        parse_ascii_digits(&bytes[17..19])?,
    );
    let mut fraction_millis = 0_i64;
    let timezone_start = if bytes[19] == b'.' {
        let mut index = 20;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == 20 {
            return None;
        }
        let fraction = &bytes[20..index];
        let digits = fraction.len().min(3);
        fraction_millis = parse_ascii_digits(&fraction[..digits])?;
        for _ in digits..3 {
            fraction_millis *= 10;
        }
        index
    } else {
        19
    };
    let timezone = &bytes[timezone_start..];
    let offset_minutes = if timezone == b"Z" || timezone == b"z" {
        0
    } else {
        if timezone.len() != 6 || !matches!(timezone[0], b'+' | b'-') || timezone[3] != b':' {
            return None;
        }
        let offset_hours = parse_ascii_digits(&timezone[1..3])?;
        let offset_minutes_part = parse_ascii_digits(&timezone[4..6])?;
        if offset_hours > 23 || offset_minutes_part > 59 {
            return None;
        }
        let offset_minutes = offset_hours * 60 + offset_minutes_part;
        if timezone[0] == b'-' {
            -offset_minutes
        } else {
            offset_minutes
        }
    };

    if minute > 59 || second > 59 || fraction_millis > 999 {
        return None;
    }
    let mut day = days_from_civil(year, month, day);
    if hour == 24 {
        if minute != 0 || second != 0 || fraction_millis != 0 {
            return None;
        }
        day = day.checked_add(1)?;
        hour = 0;
    } else if hour > 23 {
        return None;
    }
    let local_millis = day
        .checked_mul(86_400_000)?
        .checked_add(hour * 3_600_000)?
        .checked_add(minute * 60_000)?
        .checked_add(second * 1_000)?
        .checked_add(fraction_millis)?;
    Some(IsoTimestamp(
        local_millis.checked_sub(offset_minutes * 60_000)?,
    ))
}

fn journal_operations(records: Vec<JournalRecord>) -> Vec<JournalOperation> {
    let mut positions = BTreeMap::new();
    let mut operations = Vec::new();
    for record in records {
        let event_id = match &record {
            JournalRecord::Begin { event_id, .. } | JournalRecord::End { event_id, .. } => event_id,
            JournalRecord::Sentinel { .. } => continue,
        };
        let index = match positions.get(event_id) {
            Some(index) => *index,
            None => {
                let index = operations.len();
                positions.insert(event_id.clone(), index);
                operations.push(JournalOperation {
                    event_id: event_id.clone(),
                    ..JournalOperation::default()
                });
                index
            }
        };
        let operation = &mut operations[index];
        match record {
            JournalRecord::Begin {
                ts,
                command,
                argv,
                worktree,
                recovery,
                undo,
                ..
            } => {
                operation.started_at = Some(ts);
                operation.command = Some(command);
                operation.argv = Some(argv);
                operation.worktree = worktree;
                if recovery.is_some() {
                    operation.recovery = recovery;
                }
                if undo.is_some() {
                    operation.undo = undo;
                }
            }
            JournalRecord::End {
                ts,
                status,
                exit_code,
                duration_ms,
                error_message,
                error,
                output_preview,
                recovery,
                lifecycle_hooks,
                undo,
                ..
            } => {
                operation.ended_at = Some(ts);
                operation.status = Some(status);
                operation.exit_code = exit_code;
                operation.duration_ms = Some(duration_ms);
                operation.error_message = error_message;
                operation.error = error;
                operation.output_preview = output_preview;
                if recovery.is_some() {
                    operation.recovery = recovery;
                }
                if lifecycle_hooks.is_some() {
                    operation.lifecycle_hooks = lifecycle_hooks;
                }
                if undo.is_some() {
                    operation.undo = undo;
                }
            }
            JournalRecord::Sentinel { .. } => {}
        }
    }
    operations
}

fn render_journal_operation(operation: JournalOperation, undoable: bool, redoable: bool) -> Value {
    let output = operation
        .output_preview
        .as_deref()
        .map(|preview| {
            serde_json::from_str::<Value>(preview)
                .unwrap_or_else(|_| Value::String(preview.to_owned()))
        })
        .unwrap_or(Value::Null);
    json!({
        "eventId": operation.event_id,
        "command": operation.command,
        "argv": operation.argv,
        "worktree": operation.worktree,
        "status": operation.status.as_ref().map(journal_status_name),
        "recordedAt": operation.ended_at.as_deref().or(operation.started_at.as_deref()),
        "startedAt": operation.started_at,
        "endedAt": operation.ended_at,
        "exitCode": operation.exit_code,
        "durationMs": operation.duration_ms,
        "errorMessage": operation.error_message,
        "error": operation.error,
        "output": output,
        "recovery": operation.recovery,
        "lifecycleHooks": operation.lifecycle_hooks,
        "undoable": undoable,
        "undoReason": operation.undo.and_then(|undo| undo.reason),
        "redoable": redoable,
    })
}

fn journal_status_name(status: &JournalStatus) -> &'static str {
    match status {
        JournalStatus::Ok => "ok",
        JournalStatus::Error => "error",
    }
}

fn run_assign(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let usage = || {
        CliCommandError::Invalid(
            "usage: assign -c <changelist> [-d <description>] <files...>".to_owned(),
        )
    };
    let mut target = None;
    let mut description = None;
    let mut file_arguments = Vec::new();
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-c" => target = Some(arguments.next().ok_or_else(usage)?),
            "-d" => description = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "--" => {
                file_arguments.extend(arguments);
                break;
            }
            flag if flag.starts_with('-') => return Err(usage()),
            _ => file_arguments.push(argument),
        }
    }
    let target = target.ok_or_else(usage)?;
    if file_arguments.is_empty() {
        return Err(usage());
    }
    crate::workspace::validate_changelist_name(target)
        .map_err(|error| CliCommandError::Invalid(error.to_string()))?;

    let context = workspace_context(repo_root)?;
    let mut state = context
        .store
        .read(timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut stored_paths = Vec::new();
    let mut records = Vec::new();
    for argument in file_arguments {
        let requested_path = repo_relative_argument(repo_root, argument)?;
        if opened_entry(&state, repo_root, &requested_path).is_none() {
            auto_open_for_assign(&context, &requested_path)?;
            state = context
                .store
                .read(timestamp_now()?)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        }
        let Some((mut source, stored_path, _depot_path)) =
            opened_entry(&state, repo_root, &requested_path)
        else {
            return Err(CliCommandError::Invalid(format!(
                "file is not opened: {requested_path}"
            )));
        };
        if stored_paths.contains(&stored_path) {
            continue;
        }
        stored_paths.push(stored_path);
        if source == *target {
            if let Some((name, _)) = state.changelists.iter().find(|(name, change)| {
                *name != target
                    && change.files.iter().any(|file| {
                        state_relative_path(repo_root, &file.workspace_path) == requested_path
                            && !crate::workspace_ops::has_explicit_chunk_owner(
                                &state,
                                &file.depot_path,
                                name,
                            )
                    })
            }) {
                source = name.clone();
            }
        }
        let target_rows = state.changelists.get(target).map_or(0, |change| {
            change
                .files
                .iter()
                .filter(|file| {
                    state_relative_path(repo_root, &file.workspace_path) == requested_path
                })
                .count()
        });
        let action = if source == *target && target_rows == 1 {
            "already"
        } else {
            "assigned"
        };
        let mut record = serde_json::Map::new();
        record.insert("path".to_owned(), json!(requested_path));
        record.insert("action".to_owned(), json!(action));
        record.insert("cl".to_owned(), json!(target));
        if source != *target {
            record.insert("from".to_owned(), json!(source));
        }
        records.push(Value::Object(record));
    }
    context
        .store
        .assign_files_with_description(&stored_paths, target, description, &timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(Value::Array(records))
}

fn auto_open_for_assign(
    context: &WorkspaceContext,
    requested_path: &str,
) -> Result<(), CliCommandError> {
    let repository = context.repository.native_repository();
    let status = repository
        .status_file(Path::new(requested_path))
        .map_err(|error| {
            CliCommandError::Failed(format!("could not inspect {requested_path}: {error}"))
        })?;
    if status.is_empty() {
        return Ok(());
    }
    let action = if status.intersects(Status::INDEX_NEW | Status::WT_NEW) {
        "add"
    } else if status.intersects(Status::INDEX_DELETED | Status::WT_DELETED) {
        "delete"
    } else {
        "edit"
    };
    let file_type = if action == "delete" {
        "text".to_owned()
    } else {
        classify_workspace_file(context.repo_root.join(requested_path))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
            .as_str()
            .to_owned()
    };
    let (workspace_path, have_rev) = if action == "add" {
        (requested_path.to_owned(), "0".to_owned())
    } else {
        let head = context.repository.head_commit().map_err(|error| {
            CliCommandError::Failed(format!("could not read HEAD for {requested_path}: {error}"))
        })?;
        match context
            .repository
            .lookup_blob_at(head, requested_path)
            .map_err(|error| {
                CliCommandError::Failed(format!(
                    "could not read {requested_path} revision: {error}"
                ))
            })? {
            Some(oid) => (requested_path.to_owned(), oid.to_string()),
            None => {
                let entries = context.repository.list_tree(head).map_err(|error| {
                    CliCommandError::Failed(format!("could not resolve {requested_path}: {error}"))
                })?;
                let mut matches = entries.into_iter().filter(|entry| {
                    entry.kind == Some(git2::ObjectType::Blob)
                        && normalize_workspace_path(&entry.path) == requested_path
                });
                let entry = matches.next().ok_or_else(|| {
                    CliCommandError::Failed(format!("HEAD has no file matching '{requested_path}'"))
                })?;
                if matches.next().is_some() {
                    return Err(CliCommandError::Failed(format!(
                        "multiple HEAD paths match '{requested_path}'"
                    )));
                }
                (entry.path, entry.oid.to_string())
            }
        }
    };
    let timestamp = timestamp_now()?;
    context
        .store
        .open_file(
            DEFAULT_CHANGELIST,
            OpenedFile {
                workspace_path,
                depot_path: format!("//depot/{requested_path}"),
                action: action.to_owned(),
                file_type,
                have_rev,
                opened_at: timestamp.clone(),
                auto: Some(true),
                moved_from: None,
            },
            &timestamp,
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))
}

fn parse_chunk_spec(
    repo_root: &Path,
    spec: &str,
) -> Result<(String, usize, usize), CliCommandError> {
    let Some((file, range)) = spec.rsplit_once(':') else {
        return Err(CliCommandError::Invalid(format!(
            "expected <file>:<startLine>-<endLine>, got \"{spec}\""
        )));
    };
    let Some((start, end)) = range.split_once('-') else {
        return Err(CliCommandError::Invalid(format!(
            "expected <file>:<startLine>-<endLine>, got \"{spec}\""
        )));
    };
    let start = start
        .parse::<usize>()
        .map_err(|_| CliCommandError::Invalid(format!("invalid line range in \"{spec}\"")))?;
    let end = end
        .parse::<usize>()
        .map_err(|_| CliCommandError::Invalid(format!("invalid line range in \"{spec}\"")))?;
    if start == 0 || end < start {
        return Err(CliCommandError::Invalid(format!(
            "invalid line range {start}-{end}"
        )));
    }
    Ok((repo_relative_argument(repo_root, file)?, start, end))
}

fn chunk_intersects(view: &ChunkView, start: usize, end: usize) -> bool {
    let view_end = view.worktree_start + view.worktree_lines.max(1) - 1;
    view.worktree_start <= end && start <= view_end
}

fn run_chunk(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    run_chunk_with_source(args, repo_root, None)
}

pub(crate) fn run_review_chunk(
    args: &[String],
    repo_root: &Path,
    source: &str,
) -> Result<(), String> {
    run_chunk_with_source(args, repo_root, Some(source))
        .map(|_| ())
        .map_err(|error| match error {
            CliCommandError::Invalid(message) | CliCommandError::Failed(message) => message,
            CliCommandError::FailedWithHint { error, hint }
            | CliCommandError::FailedWithDetail { error, hint, .. } => format!("{error} {hint}"),
        })
}

fn run_chunk_with_source(
    args: &[String],
    repo_root: &Path,
    source: Option<&str>,
) -> Result<Value, CliCommandError> {
    let (unassign, target, spec) = match args {
        [flag, target, spec] if flag == "-c" => (false, Some(target.as_str()), spec.as_str()),
        [flag, spec] if flag == "-d" => (true, None, spec.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: chunk -c <changelist> <file>:<start>-<end> | chunk -d <file>:<start>-<end>"
                    .to_owned(),
            ));
        }
    };
    if target == Some(DEFAULT_CHANGELIST) {
        return Err(CliCommandError::Invalid(
            "assign chunks to a named changelist; unassigned chunks already belong to default"
                .to_owned(),
        ));
    }
    if let Some(target) = target {
        crate::workspace::validate_changelist_name(target)
            .map_err(|error| CliCommandError::Invalid(error.to_string()))?;
    }

    let context = workspace_context(repo_root)?;
    let (requested_path, start, end) = parse_chunk_spec(repo_root, spec)?;
    let mut state = context
        .store
        .read(timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if source.is_none() && opened_entry(&state, repo_root, &requested_path).is_none() {
        auto_open_for_assign(&context, &requested_path)?;
        state = context
            .store
            .read(timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    let Some((_source, _stored_path, depot_path)) =
        opened_entry(&state, repo_root, &requested_path)
    else {
        return Err(CliCommandError::Invalid(format!(
            "file is not opened: {requested_path}"
        )));
    };
    let head_lookup_path = find_opened_file(&state, &requested_path)
        .map(|file| state_relative_path(repo_root, file.head_workspace_path()))
        .unwrap_or_else(|| requested_path.clone());
    let head = context
        .repository
        .read_head_worktree_form(Path::new(&head_lookup_path))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .ok_or_else(|| {
            CliCommandError::Invalid(format!(
                "{requested_path} has no HEAD version; chunk assignment needs an existing text file"
            ))
        })?;
    let work = context
        .repository
        .read_worktree_bytes(Path::new(&requested_path))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .ok_or_else(|| {
            CliCommandError::Invalid(format!("{requested_path} does not exist in the worktree"))
        })?;
    let views = crate::workspace_ops::chunks_for_file(
        &state,
        &depot_path,
        &head,
        &work,
        DEFAULT_CHANGELIST,
    );
    let selected: Vec<usize> = views
        .iter()
        .filter(|view| chunk_intersects(view, start, end))
        .map(|view| view.index)
        .collect();
    if selected.is_empty() {
        return Err(CliCommandError::Invalid(format!(
            "no changed lines in {requested_path} within {start}-{end}"
        )));
    }

    let timestamp = timestamp_now()?;
    for index in &selected {
        if unassign {
            context
                .store
                .unassign_chunk_from_source(&depot_path, &head, &work, *index, source, &timestamp)
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        } else {
            let Some(assignment_target) = target else {
                return Err(CliCommandError::Invalid(
                    "usage: chunk -c <changelist> <file>:<start>-<end>".to_owned(),
                ));
            };
            context
                .store
                .assign_chunk_from_source(
                    ChunkAssignmentRequest {
                        depot_path: &depot_path,
                        head: &head,
                        work: &work,
                        index: *index,
                        changelist: assignment_target,
                        fallback_cl: DEFAULT_CHANGELIST,
                        timestamp: &timestamp,
                    },
                    source,
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        }
    }

    let mut record = serde_json::Map::new();
    record.insert("path".to_owned(), json!(requested_path));
    record.insert("chunkCount".to_owned(), json!(selected.len()));
    if let Some(target) = target {
        record.insert("cl".to_owned(), json!(target));
    }
    Ok(Value::Array(vec![Value::Object(record)]))
}

fn run_chunks(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let filter = match args {
        [] => None,
        [argument] => Some(repo_relative_argument(repo_root, argument)?),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: chunks [<path>]".to_owned(),
            ));
        }
    };
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let mut state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    reconcile_auto_discovered_files(&context, &mut state, &timestamp)?;
    let mut files = BTreeMap::new();
    for changelist in state.changelists.values() {
        for file in &changelist.files {
            if matches!(file.action.as_str(), "edit" | "move") && file.file_type == "text" {
                let path = state_relative_path(repo_root, &file.workspace_path);
                files
                    .entry(path)
                    .or_insert_with(|| (file.depot_path.clone(), file.clone()));
            }
        }
    }
    if let Some(filter) = &filter {
        if !files.contains_key(filter) {
            return Err(CliCommandError::Invalid(format!(
                "no opened files match {filter}"
            )));
        }
    }

    let mut records = Vec::new();
    for (path, (depot_path, file)) in files {
        if filter.as_ref().is_some_and(|value| value != &path) {
            continue;
        }
        let head_path = state_relative_path(repo_root, file.head_workspace_path());
        let Some(head) = context
            .repository
            .read_head_worktree_form(Path::new(&head_path))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
        else {
            continue;
        };
        let Some(work) = context
            .repository
            .read_worktree_bytes(Path::new(&path))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
        else {
            continue;
        };
        for view in crate::workspace_ops::chunks_for_file(
            &state,
            &depot_path,
            &head,
            &work,
            DEFAULT_CHANGELIST,
        ) {
            records.push(chunk_record(&path, &view));
        }
    }
    Ok(Value::Array(records))
}

fn chunk_record(path: &str, view: &ChunkView) -> Value {
    json!({
        "path": path,
        "index": view.index,
        "worktreeStart": view.worktree_start,
        "worktreeLines": view.worktree_lines,
        "headStart": view.head_start,
        "headLines": view.head_lines,
        "cl": view.cl,
    })
}

fn opened_workspace_type(
    repo_root: &Path,
    action: &str,
    path: &str,
    status_type: &str,
) -> Result<String, CliCommandError> {
    if action == "delete" || path.is_empty() {
        return Ok(status_type.to_owned());
    }
    Ok(classify_workspace_file(repo_root.join(path))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?
        .as_str()
        .to_owned())
}

fn run_opened(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let changelist = match args {
        [] => None,
        [all] if all == "-a" => None,
        [flag, name] if flag == "-c" => Some(name.as_str()),
        [all, flag, name] if all == "-a" && flag == "-c" => Some(name.as_str()),
        [flag, name, all] if flag == "-c" && all == "-a" => Some(name.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: opened [-c <changelist>] [-a]".to_owned(),
            ));
        }
    };
    let context = workspace_context(repo_root)?;
    let state = context
        .store
        .read(timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if let Some(name) = changelist {
        if !state.changelists.contains_key(name) {
            return Err(CliCommandError::Invalid(format!(
                "changelist '{name}' does not exist"
            )));
        }
    }
    let status = crate::status::run_for_opened(&[], repo_root).map_err(|error| match error {
        crate::status::StatusError::Invalid(message) => CliCommandError::Invalid(message),
        crate::status::StatusError::Failed(message) => CliCommandError::Failed(message),
    })?;
    let mut files_by_cl: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut pending_paths = BTreeSet::new();
    for (name, value) in &state.changelists {
        for file in &value.files {
            let path = if file.action == "move" {
                normalize_workspace_path_preserving_case(&git_relative_path(
                    repo_root,
                    &file.workspace_path,
                ))
            } else {
                state_relative_path(repo_root, &file.workspace_path)
            };
            pending_paths.insert(path.clone());
            if changelist.is_some_and(|requested| requested != name)
                || !crate::workspace_ops::file_visible_for_changelist_from_repository(
                    &state,
                    name,
                    file,
                    &context.repository,
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?
            {
                continue;
            }
            let action = status["files"]
                .as_array()
                .and_then(|files| files.iter().find(|file| file["path"] == path))
                .and_then(|file| file["action"].as_str())
                .unwrap_or(&file.action);
            let file_type = opened_workspace_type(repo_root, action, &path, &file.file_type)?;
            let mut record = serde_json::Map::new();
            record.insert("path".to_owned(), json!(path));
            if let Some(moved_from) = file.moved_from.as_deref() {
                record.insert(
                    "oldPath".to_owned(),
                    json!(normalize_workspace_path_preserving_case(
                        &git_relative_path(repo_root, moved_from)
                    )),
                );
            }
            record.insert("cl".to_owned(), json!(name));
            record.insert(
                "rev".to_owned(),
                json!(if action == "add" { "1" } else { "head" }),
            );
            record.insert("action".to_owned(), json!(action));
            record.insert("type".to_owned(), json!(file_type));
            files_by_cl
                .entry(name.clone())
                .or_default()
                .push(Value::Object(record));
        }
    }
    for file in status["files"].as_array().cloned().unwrap_or_default() {
        if file["path"]
            .as_str()
            .is_some_and(|path| pending_paths.contains(path))
        {
            continue;
        }
        let file_changelist = file["cl"].as_str().unwrap_or(DEFAULT_CHANGELIST);
        if changelist.is_some_and(|name| name != file_changelist) {
            continue;
        }
        let action = file["action"].as_str().unwrap_or_default();
        let path = file["path"].as_str().unwrap_or("");
        let file_type = opened_workspace_type(
            repo_root,
            action,
            path,
            if action == "delete" && !path.is_empty() {
                state
                    .changelists
                    .get(file_changelist)
                    .and_then(|cl| {
                        cl.files.iter().find(|f| {
                            f.action == "delete"
                                && normalize_workspace_path(&f.workspace_path)
                                    == normalize_workspace_path(path)
                        })
                    })
                    .map_or(file["type"].as_str().unwrap_or(""), |f| {
                        f.file_type.as_str()
                    })
            } else {
                file["type"].as_str().unwrap_or("")
            },
        )?;
        files_by_cl
            .entry(file_changelist.to_owned())
            .or_default()
            .push(json!({
                "path": file["path"],
                "cl": file_changelist,
                "rev": if action == "add" { "1" } else { "head" },
                "action": action,
                "type": file_type,
            }));
    }

    let mut changelists = Vec::new();
    for (name, value) in &state.changelists {
        let Some(files) = files_by_cl.remove(name) else {
            continue;
        };
        let mut record = serde_json::Map::new();
        record.insert("cl".to_owned(), json!(name));
        record.insert("description".to_owned(), json!(value.description));
        record.insert("files".to_owned(), Value::Array(files));
        let blocked: Vec<&str> = value
            .blocks
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|block| block.op == "submit")
            .map(|_| "submit")
            .collect();
        if !blocked.is_empty() {
            record.insert("blockedOperations".to_owned(), json!(blocked));
        }
        changelists.push(Value::Object(record));
    }
    Ok(json!({
        "changelists": changelists,
        "conflicts": status["conflicts"],
        "diagnostics": status["diagnostics"],
    }))
}

fn run_shelf(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let Some((subcommand, subcommand_args)) = args.split_first() else {
        return Err(CliCommandError::Invalid(
            "usage: shelf save [cl] | shelf list | shelf show [id] | shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f] | shelf delete <id>".to_owned(),
        ));
    };
    match subcommand.as_str() {
        "save" => run_shelf_save(subcommand_args, repo_root),
        "list" if subcommand_args.is_empty() => run_shelf_list(repo_root),
        "show" => run_shelf_show(subcommand_args, repo_root),
        "restore" => crate::shelf_restore::run(subcommand_args, repo_root)
            .map_err(|error| match error {
                crate::shelf_restore::ShelfRestoreError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::shelf_restore::ShelfRestoreError::Failed(message) => {
                    CliCommandError::Failed(message)
                }
            })
            .and_then(|data| render_shelf_restore_output(&data)),
        "delete" => run_shelf_delete(subcommand_args, repo_root),
        _ => Err(CliCommandError::Invalid(
            "usage: shelf save [cl] | shelf list | shelf show [id] | shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f] | shelf delete <id>".to_owned(),
        )),
    }
}

fn render_shelf_restore_output(data: &Value) -> Result<Value, CliCommandError> {
    if data
        .as_array()
        .and_then(|records| records.first())
        .and_then(|record| record.get("dryRun"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Ok(data.clone());
    }

    let restores = data.as_array().ok_or_else(|| {
        CliCommandError::Failed("shelf restore result is not a restore receipt list".to_owned())
    })?;
    let mut files = Vec::new();
    for restore in restores {
        let id = restore.get("id").and_then(Value::as_str).ok_or_else(|| {
            CliCommandError::Failed("shelf restore receipt is missing a shelf id".to_owned())
        })?;
        let changelist = restore
            .get("targetCl")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                CliCommandError::Failed(
                    "shelf restore receipt is missing a target changelist".to_owned(),
                )
            })?;
        let inferred = restore
            .get("inferred")
            .and_then(Value::as_bool)
            .ok_or_else(|| {
                CliCommandError::Failed(
                    "shelf restore receipt is missing its inferred flag".to_owned(),
                )
            })?;
        let restored_files = restore
            .get("files")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                CliCommandError::Failed("shelf restore receipt is missing its files".to_owned())
            })?;
        for file in restored_files {
            let path = file.get("path").and_then(Value::as_str).ok_or_else(|| {
                CliCommandError::Failed("shelf restore file is missing its path".to_owned())
            })?;
            let action = file.get("action").and_then(Value::as_str).ok_or_else(|| {
                CliCommandError::Failed("shelf restore file is missing its action".to_owned())
            })?;
            files.push(json!({
                "path": path,
                "action": action,
                "cl": changelist,
                "id": id,
                "inferred": inferred,
            }));
        }
    }
    Ok(Value::Array(files))
}

fn resolve_shelf_changelist(
    state: &PendingState,
    explicit: Option<&str>,
) -> Result<(String, bool), CliCommandError> {
    if let Some(raw) = explicit {
        let name = raw.trim();
        validate_changelist_name(name)
            .map_err(|error| CliCommandError::Invalid(error.to_string()))?;
        let Some(changelist) = state.changelists.get(name) else {
            return Err(CliCommandError::Invalid(format!(
                "changelist '{name}' does not exist"
            )));
        };
        if changelist.files.is_empty() {
            return Err(CliCommandError::Invalid(format!(
                "changelist '{name}' has no opened files"
            )));
        }
        return Ok((name.to_owned(), false));
    }

    let candidates = state
        .changelists
        .iter()
        .filter(|(_, changelist)| !changelist.files.is_empty())
        .map(|(name, _)| name.clone())
        .collect::<Vec<_>>();
    if state
        .changelists
        .get(DEFAULT_CHANGELIST)
        .is_some_and(|changelist| !changelist.files.is_empty())
    {
        return Ok((DEFAULT_CHANGELIST.to_owned(), true));
    }
    match candidates.as_slice() {
        [] => Err(CliCommandError::Invalid(
            "no non-empty pending changelist to use".to_owned(),
        )),
        [name] => Ok((name.clone(), true)),
        _ => Err(CliCommandError::Invalid(format!(
            "ambiguous pending changelist; candidates: {}",
            candidates.join(", ")
        ))),
    }
}

fn shelf_file_type(
    file: &crate::sidecar::OpenedFile,
    absolute_path: &Path,
) -> Result<ShelfFileType, String> {
    if file.action == "delete" {
        return match file.file_type.as_str() {
            "text" => Ok(ShelfFileType::Text),
            "binary" => Ok(ShelfFileType::Binary),
            other => Err(format!(
                "{} - unsupported shelf file type {other}",
                file.depot_path
            )),
        };
    }
    match classify_workspace_file(absolute_path).map_err(|error| {
        format!(
            "{} - could not classify working file {}: {error}",
            file.depot_path,
            absolute_path.display()
        )
    })? {
        WorkspaceFileType::Text => Ok(ShelfFileType::Text),
        WorkspaceFileType::Binary => Ok(ShelfFileType::Binary),
        WorkspaceFileType::Symlink => Err(format!(
            "{} - symlink files are not supported by shelf archives",
            file.depot_path
        )),
    }
}

fn build_shelf_archive(
    context: &WorkspaceContext,
    state: &PendingState,
    source_cl: &str,
) -> Result<ShelfArchive, String> {
    let changelist = state
        .changelists
        .get(source_cl)
        .ok_or_else(|| format!("changelist '{source_cl}' does not exist"))?;
    let mut files = changelist.files.iter().collect::<Vec<_>>();
    files.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));

    let user = context
        .repository
        .local_config_value("user.name")
        .map_err(|error| error.to_string())?
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "soda".to_owned());
    let client = context
        .repository
        .local_config_value("pack.client")
        .map_err(|error| error.to_string())?
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "SODA-CLIENT".to_owned());
    let datime = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "system clock is before Unix epoch".to_owned())?
            .as_secs(),
    )
    .map_err(|_| "shelf timestamp exceeds supported range".to_owned())?;
    let mut metadata = ShelfMetadata::new(
        "soda:0",
        user,
        client,
        datime,
        vec![changelist.description.clone()],
    );
    if let Some(block) = changelist
        .blocks
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|block| block.op == "submit")
    {
        metadata
            .provenance
            .insert("BlockedOperations".to_owned(), "submit".to_owned());
        if let Some(reason) = &block.reason {
            metadata
                .provenance
                .insert("BlockSubmitReason".to_owned(), reason.clone());
        }
    }

    let mut records = Vec::with_capacity(files.len());
    for file in files {
        let relative =
            repo_relative_argument_preserving_case(&context.repo_root, &file.workspace_path)
                .map_err(|error| match error {
                    CliCommandError::Invalid(message) | CliCommandError::Failed(message) => message,
                    CliCommandError::FailedWithHint { error, hint }
                    | CliCommandError::FailedWithDetail { error, hint, .. } => {
                        format!("{error} {hint}")
                    }
                })?;
        let absolute_path = context.repo_root.join(&relative);
        let file_type = shelf_file_type(file, &absolute_path)?;
        let (changed, original) = match file.action.as_str() {
            "add" => {
                let changed = context
                    .repository
                    .read_worktree_bytes(Path::new(&relative))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        format!(
                            "{} - working file is missing; cannot save shelf",
                            file.depot_path
                        )
                    })?;
                (Some(changed), None)
            }
            "edit" => {
                let original = context
                    .repository
                    .read_blob_at_head(Path::new(&relative))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        format!(
                            "{} - cannot read HEAD blob for shelf original",
                            file.depot_path
                        )
                    })?;
                let worktree = context
                    .repository
                    .read_worktree_bytes(Path::new(&relative))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        format!(
                            "{} - working file is missing; cannot save shelf",
                            file.depot_path
                        )
                    })?;
                let assignments = state
                    .chunk_ownership
                    .as_ref()
                    .and_then(|ownership| ownership.get(&file.depot_path))
                    .cloned()
                    .unwrap_or_default();
                let changed = if file.file_type == "text" && !assignments.is_empty() {
                    let head = context
                        .repository
                        .read_head_worktree_form(Path::new(&relative))
                        .map_err(|error| error.to_string())?
                        .ok_or_else(|| {
                            format!(
                                "{} - cannot read HEAD checkout form for shelf chunk",
                                file.depot_path
                            )
                        })?;
                    crate::chunks::materialize_with_ownership(
                        &head,
                        &worktree,
                        &assignments,
                        source_cl,
                        DEFAULT_CHANGELIST,
                    )
                } else {
                    worktree
                };
                (Some(changed), Some(original))
            }
            "delete" => {
                let original = context
                    .repository
                    .read_blob_at_head(Path::new(&relative))
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        format!(
                            "{} - cannot read HEAD blob for shelf original",
                            file.depot_path
                        )
                    })?;
                (None, Some(original))
            }
            action => {
                return Err(format!(
                    "{} - shelf save does not support action '{action}'",
                    file.depot_path
                ));
            }
        };
        let action = match file.action.as_str() {
            "add" => ShelfAction::Add,
            "edit" => ShelfAction::Edit,
            "delete" => ShelfAction::Delete,
            _ => unreachable!("unsupported shelf action was rejected above"),
        };
        let depot_path = format!("//depot/{relative}");
        records.push(ShelfFileRecord::new(
            action, file_type, depot_path, changed, original,
        ));
    }

    Ok(ShelfArchive::new(metadata, records))
}

fn run_shelf_save(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    run_shelf_save_with_lock_options(args, repo_root, crate::locks::LockOptions::default())
}

fn run_shelf_save_with_lock_options(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
) -> Result<Value, CliCommandError> {
    let explicit = match args {
        [] => None,
        [changelist] => Some(changelist.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: shelf save [cl]".to_owned(),
            ));
        }
    };
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let initial_state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let (source_cl, inferred) = resolve_shelf_changelist(&initial_state, explicit)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let resources = [
        crate::locks::LockResource::worktree(context.store.workspace_root(), &context.worktree),
        crate::locks::LockResource::repo_shelves(context.store.workspace_root()),
    ];
    let publication = crate::locks::run_guarded_resources(
        &resources,
        lock_options,
        || -> Result<(String, ShelfArchive), String> {
            let state = context
                .store
                .read(timestamp.clone())
                .map_err(|error| error.to_string())?;
            crate::snapshot::assert_native_ownership_supported(&state)?;
            let archive = build_shelf_archive(&context, &state, &source_cl)?;
            if archive.files.is_empty() {
                return Err(format!("changelist '{source_cl}' has no opened files"));
            }
            let manifest =
                shelf_manifest::read_manifest(&paths).map_err(|error| error.to_string())?;
            let shelf_id = shelf::mint_shelf_id(|candidate| {
                manifest.shelves.contains_key(candidate)
                    || paths.shelf_archive_path(candidate).exists()
            });
            shelf::write_shelf_archive(&paths, &shelf_id, &archive)
                .map_err(|error| error.to_string())?;
            shelf_manifest::upsert_manifest_entry(
                &paths,
                ShelfManifestEntry {
                    id: shelf_id.clone(),
                    source_cl: source_cl.clone(),
                    name: source_cl.clone(),
                    timestamp: timestamp.clone(),
                    extra: BTreeMap::new(),
                },
            )
            .map_err(|error| error.to_string())?;
            Ok((shelf_id, archive))
        },
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let (shelf_id, archive) = publication;

    let targets = context
        .store
        .revert_shelved_files(&context.repo_root, &source_cl, &archive, &timestamp)
        .map_err(|error| {
            CliCommandError::Failed(format!(
                "shelf {shelf_id} was published but cleanup failed: {error}"
            ))
        })?;
    if targets.len() != archive.files.len() {
        return Err(CliCommandError::Failed(format!(
            "shelf {shelf_id} was published but cleanup reverted {} of {} opened files",
            targets.len(),
            archive.files.len()
        )));
    }
    verify_shelf_cleanup(&context, &source_cl, &archive, &targets).map_err(|error| {
        CliCommandError::Failed(format!(
            "shelf {shelf_id} was saved but cleanup verification failed: {error}"
        ))
    })?;
    Ok(json!([{
        "action": "shelved",
        "id": shelf_id,
        "sourceCl": source_cl,
        "fileCount": archive.files.len(),
        "inferred": inferred,
    }]))
}

fn verify_shelf_cleanup(
    context: &WorkspaceContext,
    source_cl: &str,
    archive: &ShelfArchive,
    reverted: &[workspace_ops::RevertResult],
) -> Result<(), String> {
    let state = context
        .store
        .read("shelf-cleanup-verification")
        .map_err(|error| error.to_string())?;
    if state
        .changelists
        .get(source_cl)
        .is_some_and(|changelist| !changelist.files.is_empty())
    {
        return Err(format!(
            "source changelist '{source_cl}' still has opened files"
        ));
    }
    for file in &archive.files {
        let relative = crate::conflicts::depot_to_repo_relative(&file.depot_path);
        let normalized_relative = normalize_workspace_path(&relative);
        let path = Path::new(&relative);
        match file.action {
            DpkAction::Add => {
                if !matches!(
                    context
                        .repository
                        .read_worktree_file_mode(path)
                        .map_err(|error| error.to_string())?,
                    crate::git_engine::GitFileMode::Missing
                ) {
                    return Err(format!(
                        "added file {} remains in the worktree",
                        file.depot_path
                    ));
                }
            }
            DpkAction::Edit | DpkAction::Delete => {
                let actual = context
                    .repository
                    .read_worktree_bytes(path)
                    .map_err(|error| error.to_string())?
                    .ok_or_else(|| {
                        format!("tracked file {} is missing after cleanup", file.depot_path)
                    })?;
                let expected = reverted
                    .iter()
                    .find(|result| {
                        normalize_workspace_path(&result.target.file.workspace_path)
                            == normalized_relative
                    })
                    .ok_or_else(|| {
                        format!("no revert result was recorded for {}", file.depot_path)
                    })?
                    .replacement
                    .as_deref()
                    .ok_or_else(|| {
                        format!("revert did not restore bytes for {}", file.depot_path)
                    })?;
                if actual != expected {
                    return Err(format!(
                        "tracked file {} does not match restored bytes",
                        file.depot_path
                    ));
                }
                let expected_mode = context
                    .repository
                    .read_head_file_mode(path)
                    .map_err(|error| error.to_string())?;
                let actual_mode = context
                    .repository
                    .read_worktree_file_mode(path)
                    .map_err(|error| error.to_string())?;
                if actual_mode != expected_mode {
                    return Err(format!(
                        "tracked file {} does not match restored HEAD mode",
                        file.depot_path
                    ));
                }
            }
            _ => unreachable!("shelf archives reject unsupported actions"),
        }
    }
    Ok(())
}

fn resolve_shelf_id(
    explicit: Option<&str>,
    manifest: &shelf_manifest::ShelfManifest,
) -> Result<(String, bool), CliCommandError> {
    if let Some(raw) = explicit {
        let id = raw.trim();
        if !shelf::is_valid_shelf_id(id) {
            return Err(CliCommandError::Invalid(format!("invalid shelf id {id}")));
        }
        return Ok((id.to_owned(), false));
    }
    let ids = manifest.shelves.keys().cloned().collect::<Vec<_>>();
    match ids.as_slice() {
        [id] => Ok((id.clone(), true)),
        [] => Err(CliCommandError::Invalid("no shelf to show".to_owned())),
        _ => Err(CliCommandError::Invalid(format!(
            "ambiguous shelf; candidates: {}",
            ids.join(", ")
        ))),
    }
}

fn run_shelf_list(repo_root: &Path) -> Result<Value, CliCommandError> {
    let context = workspace_context(repo_root)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let manifest = shelf_manifest::read_manifest(&paths)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut records = Vec::with_capacity(manifest.shelves.len());
    for entry in manifest.shelves.values() {
        let archive = shelf::read_shelf_archive(&paths, &entry.id)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        records.push(json!({
            "id": entry.id,
            "sourceCl": entry.source_cl,
            "fileCount": archive.files.len(),
            "description": archive.metadata.descriptions.join("\n"),
        }));
    }
    Ok(Value::Array(records))
}

fn run_shelf_show(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let explicit = match args {
        [] => None,
        [id] => Some(id.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: shelf show [id]".to_owned(),
            ))
        }
    };
    let context = workspace_context(repo_root)?;
    let paths = WorkspacePaths::new(context.store.workspace_root());
    let manifest = shelf_manifest::read_manifest(&paths)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let (shelf_id, inferred) = resolve_shelf_id(explicit, &manifest)?;
    let Some(entry) = manifest.shelves.get(&shelf_id) else {
        return Err(CliCommandError::Failed(format!("no shelf {shelf_id}")));
    };
    let archive = shelf::read_shelf_archive(&paths, &shelf_id)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut files = archive.files;
    files.sort_by(|left, right| left.depot_path.cmp(&right.depot_path));
    Ok(Value::Array(
        files
            .into_iter()
            .map(|file| {
                json!({
                    "id": shelf_id,
                    "sourceCl": entry.source_cl,
                    "path": crate::conflicts::depot_to_repo_relative(&file.depot_path),
                    "action": file.action.as_str(),
                    "type": file.file_type.as_str(),
                    "inferred": inferred,
                })
            })
            .collect(),
    ))
}

fn run_shelf_delete(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    run_shelf_delete_with_lock_options(args, repo_root, crate::locks::LockOptions::default())
}

fn run_shelf_delete_with_lock_options(
    args: &[String],
    repo_root: &Path,
    lock_options: crate::locks::LockOptions,
) -> Result<Value, CliCommandError> {
    let [id] = args else {
        return Err(CliCommandError::Invalid(
            "usage: shelf delete <id>".to_owned(),
        ));
    };
    if !shelf::is_valid_shelf_id(id) {
        return Err(CliCommandError::Invalid(format!("invalid shelf id {id}")));
    }
    let paths = crate::workspace_init::workspace_paths_for_repo_domain(repo_root, timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let shelves_lock = crate::locks::LockResource::repo_shelves(paths.root());
    let source_cl = crate::locks::run_guarded_resource(
        &shelves_lock,
        lock_options,
        || -> Result<String, String> {
            let manifest =
                shelf_manifest::read_manifest(&paths).map_err(|error| error.to_string())?;
            let source_cl = manifest
                .shelves
                .get(id)
                .map(|entry| entry.source_cl.clone())
                .unwrap_or_default();
            shelf::read_shelf_archive(&paths, id).map_err(|error| error.to_string())?;
            shelf::remove_shelf_archive(&paths, id).map_err(|error| error.to_string())?;
            shelf_manifest::remove_manifest_entry(&paths, id).map_err(|error| error.to_string())?;
            Ok(source_cl)
        },
    )
    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(json!([{
        "id": id,
        "sourceCl": source_cl,
        "deleted": true,
    }]))
}

fn success_envelope(command: &str, data: &Value, timing_ms: u128) -> String {
    format!(
        "{{\"ok\":true,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"data\":{}}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        data
    )
}

fn success_envelope_with_hook(
    command: &str,
    data: &Value,
    timing_ms: u128,
    hook: Option<&crate::hook_protocol::HookResultV1>,
) -> String {
    let Some(hook) = hook else {
        return success_envelope(command, data, timing_ms);
    };
    let mut payload = json!({
        "ok": true,
        "command": command,
        "schemaVersion": SCHEMA_VERSION,
        "timingMs": timing_ms,
        "data": data,
        "status": "ok",
    });
    if hook.ran && hook.exit_code != 0 {
        payload["warning"] = json!(format!("{} hook exited {}", hook.hook, hook.exit_code));
    }
    format!(
        "{}\n",
        serde_json::to_string(&payload).expect("hook success envelope must serialize"),
    )
}

fn error_envelope(command: &str, error: &str, hint: Option<&str>, timing_ms: u128) -> String {
    let hint = hint
        .map(|hint| format!(",\"hint\":\"{}\"", escape_json(hint)))
        .unwrap_or_default();
    format!(
        "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\"{hint}}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        escape_json(error),
    )
}

fn error_envelope_with_detail(
    command: &str,
    error: &str,
    hint: &str,
    detail: &str,
    timing_ms: u128,
) -> String {
    format!(
        "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\",\"hint\":\"{}\",\"detail\":{detail}}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        escape_json(error),
        escape_json(hint),
    )
}

fn usage_error_envelope(
    command: &str,
    error: &str,
    hint: &str,
    schema: &str,
    timing_ms: u128,
) -> String {
    format!(
        "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\",\"hint\":\"{}\",\"schema\":\"{}\"}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        escape_json(error),
        escape_json(hint),
        escape_json(schema),
    )
}

fn commander_error_envelope(
    command: &str,
    error: &str,
    missing_parameter: Option<&str>,
    timing_ms: u128,
) -> String {
    let missing_parameter = missing_parameter
        .map(|name| format!(",\"missingParameter\":\"{}\"", escape_json(name)))
        .unwrap_or_default();
    format!(
        "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\",\"hint\":\"{}\"{},\"schema\":\"sd schema {}\"}}\n",
        escape_json(command),
        SCHEMA_VERSION,
        timing_ms,
        escape_json(error),
        escape_json(USAGE_HINT),
        missing_parameter,
        escape_json(command),
    )
}

fn escape_json(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0C}' => escaped.push_str("\\f"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            character if character <= '\u{1F}' => {
                escaped.push_str(&format!("\\u{:04x}", character as u32));
            }
            character => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    #[path = "../config_error_envelope_contract_tests.rs"]
    mod config_error_envelope_contract_tests;

    use super::{
        attach_lifecycle_hook, classify, is_public_dispatch_command, map_submit_lock_error,
        progress_command, read_repository_head, render, render_at, workspace_context,
        Classification, CliOutput, GitRepository, LifecycleDispatch, RuntimeJournalCapture,
        COMMAND_ERROR_EXIT_CODE, INVALID_INPUT_EXIT_CODE, SPECIAL_PUBLIC_COMMANDS,
        SUCCESS_EXIT_CODE, VERSION, WORKSPACE_COMMANDS,
    };
    use crate::dpk::{read_archive, write_archive, DpkAction, DpkFileType, DpkManifest, DpkRecord};
    use crate::journal::{
        append_record, ErrorMetadata, JournalLifecycleHook, JournalRecord, JournalStatus,
        LifecycleHooks, RecoveryMetadata, UndoMetadata,
    };
    use crate::locks::{LockError, LockReleaseError};
    use crate::sidecar::{
        self, ChunkAssignment, OpenedFile, PendingChangelist, WorkspaceState, STATE_VERSION,
    };
    use crate::test_support::{Required, RequiredErr};
    use crate::undo::{
        read_history, read_snapshot_manifest, write_history, write_history_restore_journal,
        write_redo_retention_journal, HistoryDirection, HistoryRestoreJournal,
        HistoryRestoreJournalPhase, RedoRetentionJournal, RedoRetentionJournalPhase, UndoHistory,
        UndoOperation, UndoSnapshotRef, UndoStatus, HISTORY_RESTORE_JOURNAL_VERSION,
        REDO_RETENTION_JOURNAL_VERSION, UNDO_VERSION,
    };
    use crate::workspace::{default_pending_state, DEFAULT_CHANGELIST};
    use crate::workspace_init::cli_workspace;
    use crate::workspace_store::WorkspaceStoreError;
    use git2::{IndexEntry, IndexTime, Oid, Repository, Signature, Time};
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs;
    use std::io::{self, ErrorKind};
    use std::path::{Path, PathBuf};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn repository_owner_rejection_guides_startup_recovery() {
        let error =
            crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
                code: "Owner".to_owned(),
                message:
                    "repository path 'C:/Users/marcusm/repos/eidos' is not owned by current user"
                        .to_owned(),
            });
        let hints = ["init", "uninit"].map(|command| {
            let output = super::staged_index_error_output(command, &error, Instant::now());
            let envelope: Value =
                serde_json::from_str(&output.stdout).required("startup error envelope");
            envelope["hint"]
                .as_str()
                .required("startup hint")
                .to_owned()
        });
        let recovery = "Verify the repository owner. If you trust this repository, add 'C:/Users/marcusm/repos/eidos' to safe.directory in your global Git configuration only after confirming it is the worktree root or the Git directory of a bare repository. If the reported path is Git metadata, use the worktree root instead. Then retry.";

        assert_eq!(hints, [recovery.to_owned(), recovery.to_owned()]);
    }

    #[test]
    fn staged_index_failure_preserves_existing_non_owner_hint() {
        let error =
            crate::git_engine::GitRepositoryError::Discover(crate::git_engine::GitErrorDetails {
                code: "NotFound".to_owned(),
                message: "not a Git repository".to_owned(),
            });
        let output = super::staged_index_error_output("init", &error, Instant::now());
        let envelope: Value =
            serde_json::from_str(&output.stdout).required("startup error envelope");

        assert_eq!(envelope["hint"], "Run `sd doctor` to inspect the index.");
    }

    struct TestRepository {
        path: PathBuf,
    }

    impl TestRepository {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .required("test clock is before Unix epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!("soda-cli-workspace-{unique}"));
            fs::create_dir_all(path.join("src")).required("create test repository");
            let repository = Repository::init(&path).required("initialize test repository");
            fs::write(path.join("src/main.rs"), b"a\nb\nc\n").required("write test file");
            let mut index = repository.index().required("read test index");
            index
                .add_path(Path::new("src/main.rs"))
                .required("stage test file");
            let tree_id = index.write_tree().required("write test tree");
            index.write().required("persist test index");
            let tree = repository.find_tree(tree_id).required("find test tree");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .required("create test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "workspace command test",
                    &tree,
                    &[],
                )
                .required("create test commit");
            Self { path }
        }

        fn commit_main_file_mode(&self, mode: u32, contents: &[u8]) -> String {
            let repository = Repository::open(&self.path).required("open mode test repository");
            let parent = repository
                .head()
                .required("read mode test HEAD")
                .target()
                .required("mode test HEAD has a target");
            let blob = repository.blob(contents).required("create mode test blob");
            let mut index = repository.index().required("read mode test index");
            let existing = index
                .get_path(Path::new("src/main.rs"), 0)
                .required("read mode test index entry");
            let mut entry = IndexEntry {
                ctime: existing.ctime,
                mtime: existing.mtime,
                dev: existing.dev,
                ino: existing.ino,
                mode: existing.mode,
                uid: existing.uid,
                gid: existing.gid,
                file_size: existing.file_size,
                id: existing.id,
                flags: existing.flags,
                flags_extended: existing.flags_extended,
                path: existing.path.clone(),
            };
            entry.id = blob;
            entry.mode = mode;
            index.add(&entry).required("write mode test index entry");
            let tree_id = index.write_tree().required("write mode test tree");
            index.write().required("persist mode test index");
            let tree = repository
                .find_tree(tree_id)
                .required("find mode test tree");
            let parent = repository
                .find_commit(parent)
                .required("find mode test parent");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .required("create mode test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    "mode test commit",
                    &tree,
                    &[&parent],
                )
                .required("create mode test commit");
            blob.to_string()
        }

        fn commit_current_index(&self, message: &str) -> Oid {
            let repository = Repository::open(&self.path).required("open commit test repository");
            let parent_id = repository
                .head()
                .required("read commit test HEAD")
                .target()
                .required("commit test HEAD has a target");
            let mut index = repository.index().required("read commit test index");
            let tree_id = index.write_tree().required("write commit test tree");
            index.write().required("persist commit test index");
            let tree = repository
                .find_tree(tree_id)
                .required("find commit test tree");
            let parent = repository
                .find_commit(parent_id)
                .required("find commit test parent");
            let signature = Signature::now("Soda Test", "soda-test@example.invalid")
                .required("create commit test signature");
            repository
                .commit(
                    Some("HEAD"),
                    &signature,
                    &signature,
                    message,
                    &tree,
                    &[&parent],
                )
                .required("create commit test commit")
        }
    }

    impl Drop for TestRepository {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.path).required("remove test repository");
        }
    }

    fn seed_index_conflict(repository: &TestRepository) -> (Oid, Oid, Oid) {
        let git = Repository::open(&repository.path).required("open seeded conflict repository");
        let base = git.blob(b"base\n").required("create seeded base blob");
        let ours = git.blob(b"ours\n").required("create seeded ours blob");
        let theirs = git.blob(b"theirs\n").required("create seeded theirs blob");
        let path = Path::new("conflict.txt");
        let mut index = git.index().required("read seeded conflict index");
        index
            .remove_path(path)
            .required("remove seeded stage zero entry");
        for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
            index
                .add(&IndexEntry {
                    ctime: IndexTime::new(0, 0),
                    mtime: IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: 0o100644,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id: oid,
                    flags: (stage << 12) as u16,
                    flags_extended: 0,
                    path: path.as_os_str().as_encoded_bytes().to_vec(),
                })
                .required("add seeded conflict stage");
        }
        index.write().required("write seeded conflict index");
        fs::write(repository.path.join(path), b"<<<<<<< ours\nconflict\n")
            .required("write seeded conflict markers");
        (base, ours, theirs)
    }

    fn json_output(output: &CliOutput) -> Value {
        serde_json::from_str(&output.stdout).required("parse CLI JSON")
    }

    fn submitted_paths(repository: &Repository, commit_id: Oid) -> Vec<String> {
        let commit = repository
            .find_commit(commit_id)
            .required("find submitted commit");
        let parent = commit.parent(0).required("find submitted parent commit");
        let parent_tree = parent.tree().required("read submitted parent tree");
        let commit_tree = commit.tree().required("read submitted tree");
        let diff = repository
            .diff_tree_to_tree(Some(&parent_tree), Some(&commit_tree), None)
            .required("diff submitted commit trees");
        let mut paths = diff
            .deltas()
            .filter_map(|delta| delta.new_file().path().or_else(|| delta.old_file().path()))
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        paths.sort();
        paths
    }

    fn assert_success(output: &CliOutput, command: &str) -> Value {
        assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
        let value = json_output(output);
        assert_eq!(value["ok"], true);
        assert_eq!(value["command"], command);
        value
    }

    fn assert_invalid(output: &CliOutput, command: &str) {
        assert_eq!(
            output.exit_code, INVALID_INPUT_EXIT_CODE,
            "{}",
            output.stdout
        );
        let value = json_output(output);
        assert_eq!(value["ok"], false);
        assert_eq!(value["command"], command);
        assert!(value["error"].as_str().is_some());
    }

    fn assert_failed(output: &CliOutput, command: &str) -> Value {
        assert_eq!(
            output.exit_code, COMMAND_ERROR_EXIT_CODE,
            "{}",
            output.stdout
        );
        let value = json_output(output);
        assert_eq!(value["ok"], false);
        assert_eq!(value["command"], command);
        assert!(value["error"].as_str().is_some());
        value
    }

    #[test]
    fn update_command_rejects_arguments_before_repository_discovery() {
        let output = render_at(Path::new("not-a-repository"), ["update", "unexpected"]);

        assert_invalid(&output, "update");
        assert_eq!(
            json_output(&output)["error"],
            "soda: too many arguments for 'update'. Expected 0 arguments but got 1."
        );
    }

    fn write_submit_guard_hook(root: &Path, name: &str, body: String) {
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).required("create submit guard hooks directory");
        let hook = hooks_dir.join(name);
        fs::write(&hook, body).required("write submit guard hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .required("read submit guard hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions).required("make submit guard hook executable");
        }
    }

    fn seed_added_submit_file(
        root: &Path,
        changelist: &str,
        workspace_path: &str,
        opened_at: &str,
    ) -> PathBuf {
        assert_success(&render_at(root, ["change", changelist]), "change");
        let added_path = root.join(workspace_path);
        fs::write(&added_path, b"submitted content\n").required("write submit file");
        let context =
            crate::workspace_init::cli_workspace(root, opened_at).required("open submit workspace");
        context
            .store
            .open_file(
                changelist,
                OpenedFile {
                    workspace_path: workspace_path.to_owned(),
                    depot_path: format!("//depot/{workspace_path}"),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: opened_at.to_owned(),
                    auto: None,
                    moved_from: None,
                },
                opened_at,
            )
            .required("open submit file");
        added_path
    }

    fn commit_child(repository: &Repository, root: &Path, path: &str, contents: &[u8]) -> Oid {
        fs::write(root.join(path), contents).required("write child commit file");
        let parent = repository
            .head()
            .required("read child commit HEAD")
            .target()
            .required("child commit parent has a target");
        let mut index = repository.index().required("read child commit index");
        index
            .add_path(Path::new(path))
            .required("stage child commit file");
        let tree_id = index.write_tree().required("write child commit tree");
        index.write().required("persist child commit index");
        let tree = repository
            .find_tree(tree_id)
            .required("find child commit tree");
        let signature = Signature::new(
            "Child Author",
            "child@example.invalid",
            &Time::new(1_700_020_000, 0),
        )
        .required("create child commit signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "child commit",
                &tree,
                &[&repository
                    .find_commit(parent)
                    .required("read child commit parent")],
            )
            .required("create child commit")
    }

    fn seed_changed_unsubmit_transaction(
        repository: &TestRepository,
        phase: &str,
    ) -> (Oid, Oid, PathBuf) {
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open seeded recovery repository");
        let parent = git
            .head()
            .required("read seeded recovery parent")
            .target()
            .required("seeded recovery parent has a target");
        let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        let target_ref = git
            .head()
            .required("read seeded recovery target ref")
            .name()
            .required("seeded recovery target ref has a name")
            .to_owned();
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open seeded workspace");
        let operation_id = format!("seed-{phase}");
        let recovery_ref = format!("refs/sd/recovery/unsubmit/{operation_id}");
        git.reference(&recovery_ref, old_tip, true, "seed recovery ref")
            .required("write seeded recovery ref");
        let parent_blob = git
            .find_commit(parent)
            .required("read seeded recovery parent commit")
            .tree()
            .required("read seeded recovery parent tree")
            .get_path(Path::new("src/main.rs"))
            .required("read seeded recovery parent path")
            .id()
            .to_string();
        let old_blob = git
            .find_commit(old_tip)
            .required("read seeded recovery old commit")
            .tree()
            .required("read seeded recovery old tree")
            .get_path(Path::new("src/main.rs"))
            .required("read seeded recovery old path")
            .id()
            .to_string();

        if phase != "prepared" {
            git.reference(&target_ref, parent, true, "move seeded recovery ref")
                .required("move seeded recovery ref");
        }
        if matches!(
            phase,
            "index-restored" | "pending-recorded" | "state-updated" | "complete"
        ) {
            let parent_tree = git
                .find_commit(parent)
                .required("read seeded recovery parent for index")
                .tree()
                .required("read seeded recovery parent tree for index");
            let mut index = git.index().required("read seeded recovery index");
            index
                .read_tree(&parent_tree)
                .required("restore seeded recovery index");
            index.write().required("write seeded recovery index");
        }
        if matches!(phase, "pending-recorded" | "state-updated" | "complete") {
            let mut pending = crate::workspace::default_pending_state("seed".to_owned());
            pending.changelists.insert(
                format!("unsubmit-{operation_id}"),
                PendingChangelist {
                    description: format!("Unsubmit of {old_tip}."),
                    files: vec![OpenedFile {
                        workspace_path: root.join("src/main.rs").to_string_lossy().into_owned(),
                        depot_path: "//depot/src/main.rs".to_owned(),
                        action: "edit".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: parent_blob.clone(),
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    }],
                    created_at: "seed".to_owned(),
                    updated_at: "seed".to_owned(),
                    blocks: None,
                },
            );
            sidecar::write_pending(&context.store.lock_path().join("pending.json"), &pending)
                .required("write seeded recovery pending");
        }
        if matches!(phase, "state-updated" | "complete") {
            sidecar::write_state(
                &context.store.lock_path().join("state.json"),
                &WorkspaceState {
                    version: STATE_VERSION,
                    last_known_head: Some(parent.to_string()),
                    last_reconcile_at: Some("seed".to_owned()),
                    stale_checkout: None,
                },
            )
            .required("write seeded recovery state");
        }

        let transaction = json!({
            "version": 1,
            "operationId": operation_id,
            "targetRef": target_ref,
            "stream": null,
            "oldTip": old_tip.to_string(),
            "parent": parent.to_string(),
            "expected": [{
                "path": "src/main.rs",
                "action": "edit",
                "oldBlob": old_blob,
                "parentBlob": parent_blob,
                "type": "text"
            }],
            "changelist": format!("unsubmit-{operation_id}"),
            "recoveryRef": recovery_ref,
            "phase": phase,
            "createdAt": "seed",
            "updatedAt": "seed"
        });
        let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
        fs::write(
            &transaction_path,
            serde_json::to_vec(&transaction).required("serialize seeded recovery transaction"),
        )
        .required("write seeded recovery transaction");
        (parent, old_tip, transaction_path)
    }

    #[test]
    fn complete_unsubmit_receipt_allows_normal_command_routes() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        seed_changed_unsubmit_transaction(&repository, "complete");

        crate::workspace_init::cli_workspace(root, "verify")
            .required("complete receipt must allow workspace startup");

        let submit = render_at(root, ["submit", "-d", "Complete receipt submit"]);
        let submit_text = format!("{}{}", submit.stdout, submit.stderr);
        assert!(
            !submit_text.contains("unsubmit transaction"),
            "completed receipt blocked submit: {submit_text}"
        );

        let ancestry = render_at(root, ["merge", "ancestry", "origin/main", "-n"]);
        let ancestry_text = format!("{}{}", ancestry.stdout, ancestry.stderr);
        assert!(
            !ancestry_text.contains("unsubmit transaction"),
            "completed receipt blocked ancestry merge: {ancestry_text}"
        );

        let merge = render_at(root, ["merge", "missing-source"]);
        let merge_text = format!("{}{}", merge.stdout, merge.stderr);
        assert!(
            !merge_text.contains("unsubmit transaction"),
            "completed receipt blocked merge start: {merge_text}"
        );

        let unsubmit = render_at(root, ["unsubmit", "-a", "-n"]);
        let unsubmit_text = format!("{}{}", unsubmit.stdout, unsubmit.stderr);
        assert!(
            !unsubmit_text.contains("cannot preview while an unsubmit transaction exists"),
            "completed receipt resumed as an active unsubmit: {unsubmit_text}"
        );
    }

    #[test]
    fn active_unsubmit_receipt_keeps_command_barriers() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        seed_changed_unsubmit_transaction(&repository, "prepared");

        let submit = assert_failed(
            &render_at(root, ["submit", "-d", "Active receipt submit"]),
            "submit",
        );
        assert!(submit["error"]
            .as_str()
            .required("active receipt submit error")
            .contains("unsubmit transaction"));

        let ancestry = assert_failed(
            &render_at(root, ["merge", "ancestry", "origin/main", "-n"]),
            "merge",
        );
        assert!(ancestry["error"]
            .as_str()
            .required("active receipt ancestry error")
            .contains("unsubmit transaction"));

        let merge = assert_failed(&render_at(root, ["merge", "missing-source"]), "merge");
        assert!(merge["error"]
            .as_str()
            .required("active receipt merge error")
            .contains("unsubmit transaction"));

        let unsubmit = assert_failed(&render_at(root, ["unsubmit", "-a", "-n"]), "unsubmit");
        assert!(unsubmit["error"]
            .as_str()
            .required("active receipt unsubmit error")
            .contains("unsubmit"));
    }

    #[test]
    fn submit_lock_failure_preserves_commit_id() {
        let release = map_submit_lock_error(
            Some("deadbeef"),
            WorkspaceStoreError::LockRelease(LockReleaseError::Io {
                operation: "remove lease directory",
                path: PathBuf::from("submit-lock"),
                source: io::Error::new(ErrorKind::PermissionDenied, "denied"),
            }),
        );
        assert!(matches!(
            release,
            super::CliCommandError::Failed(message)
                if message
                    == "submitted deadbeef, but releasing the submit lock failed: \
                       could not remove lease directory submit-lock: denied"
        ));

        let compromised = map_submit_lock_error(
            Some("deadbeef"),
            WorkspaceStoreError::LockCompromised(LockError::Compromised {
                lock_dir: PathBuf::from("submit-lock"),
                reason: "heartbeat refresh failed".to_owned(),
            }),
        );
        assert!(matches!(
            compromised,
            super::CliCommandError::Failed(message)
                if message
                    == "submitted deadbeef, but releasing the submit lock failed: \
                       lock compromised at submit-lock: heartbeat refresh failed"
        ));
    }

    #[test]
    fn help_exceptions_render_text_and_succeed() {
        let expected = "sd v0.1.0 (soda-rs)\n\nUsage: sd <command> [options]\n\nOptions:\n  -h, --help  Show this help text\n  -V          Show the version\n\nCommands:\n  change <name>                         Create a named changelist\n  reword -c <changelist> -d <description>\n                                         Update a pending changelist description\n  revert [-a] [-c <changelist>] <path>...\n                                         Revert opened add/edit/delete files\n  submit [-c <changelist>] [-d <description>]\n                                         Submit opened add/edit files\n  assign -c <changelist> <path>         Move an opened file to a changelist\n  annotate <path>                       Read native HEAD line attribution\n  chunk -c <changelist> <file>:<start>-<end>\n                                         Assign changed chunks to a changelist\n  chunk -d <file>:<start>-<end>         Return changed chunks to default\n  chunks [<path>]                       Read changed chunk ownership\n  conflicts                             Read native whole-file conflicts\n  resolve <file> -u|-i|-b               Resolve one native index conflict\n  merge <stream> [-f]                   Merge a local named stream\n  merge continue                        Finalize a resolved stream merge\n          merge abort                           Abort and restore a stream merge\n  describe <cl>                         Read native commit summary\n  diff [-p <file.dpk>]                 Read the native worktree or DPK diff\n  pack [<changelist>] [-o <file.dpk>]    Write a portable DPK archive\n  apply <file.dpk> [-f] [-c <cl>] [-n]    Apply a DPK archive\n  materialize <path> [-c <cl>]            Read base and post images\n  filelog <path>                        Read native file revision history\n  files                                 Read tracked HEAD file paths\n  history                              Read native submitted commit history\n  label <name>                          Create, annotate, or delete a label\n  labels [pattern]                      Read native git tag names matching pattern\n  opened [-c <changelist>] [-a]         Read opened files\n  print <path>                          Read native HEAD file text\n  reopen -c <changelist> <path>         Move an opened file to a changelist\n  status                                 Read repository and workspace status\n";
        let expected = expected.replace("sd v0.1.0", &format!("sd v{}", super::VERSION));
        let expected = expected.replace(
            "Submit opened add/edit files\n  assign -c",
            "Submit opened add/edit files\n  unsubmit                               Move the unpublished branch tip back and reopen its changes\n  assign -c",
        );
        let expected = expected.replace(
            "          merge abort                           Abort and restore the stream",
            "  merge abort                           Abort and restore a stream merge",
        );
        let expected = expected.replace(
            "revert [-a] [-c <changelist>] <path>...\n                                         Revert opened add/edit/delete files",
            "revert [-f] [-a] [-c <changelist>] <path-or-change>...\n                                         Revert opened files or a submitted change",
        );
        let expected = expected.replace(
            "Revert opened files or a submitted change\n  submit",
            "Revert opened files or a submitted change\n  undo <eventId> [-n]                     Undo a specific operation by event ID\n  redo <eventId> [-n]                     Redo a specific operation by event ID\n  submit",
        );
        let expected = expected.replace(
            "  status                                 Read repository and workspace status\n",
            "  shelf save [cl]                       Save a pending changelist as a shelf\n  shelf list                            List saved shelves\n  shelf show [id]                       Show a saved shelf\n  shelf restore [id] [-c <target-cl>] [-k] [-n] [-d <text>] [-f]\n                                         Restore a saved shelf\n  shelf delete <id>                     Delete a saved shelf\n  init [path]                           Initialize or adopt a repository workspace\n  connect [repository-or-url]           Connect a repository to Soda\n  clone <repository-or-url> [destination]\n                                         Clone a repository and initialize Soda\n  uninit                                Remove this repository's .sd workspace\n  status                                 Read repository and workspace status\n  stream [list]                          List named streams\n  stream create <name>                   Create and enter a detached named stream\n  stream switch <name>                   Switch between the default and named streams\n  stream delete <name>                   Delete a named stream\n  stream bind <remote>/<branch>          Bind the current stream to a remote branch\n  stream unbind                           Clear or restore the current stream binding\n  stream compact [-n] [-d <text>] [-b <rev>] [-t <bytes>]\n                                         Collapse unpushed history onto a verified base\n  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n  clean [-n] [-x]                         Archive and remove untracked files\n",
        );
        let expected = expected.replace(
            "  status                                 Read repository and workspace status\n  stream [list]",
            "  status                                 Read repository and workspace status\n  hooks status                          Report live managed-hooks state\n  dev git-interlock disable -d <reason> Disable raw git interlock hooks locally\n  dev git-interlock enable              Enable raw git interlock hooks locally\n  dev git-interlock status              Report local git interlock bypass state\n  dev perf <on|off|status>              Toggle or report the sticky perf marker\n  stream [list]",
        );
        let expected = expected.replace(
            "  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n",
            "  pull [-r <remote>] [-n] [-f] [-e] [<branch>]\n                                         Reconcile the current stream from a remote\n  push [-r <remote>] [-n] [-t <target>] [<branch>]\n                                         Publish the current stream to a remote\n  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision\n",
        );
        let expected = expected.replace(
            "  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  rewind",
            "  sync [-r <remote>] [-n] [-f]            Reconcile and publish the current stream\n  update                                 Run `sd sync`, then build Soda\n  config [list|get|set|unset|path|migrate] Manage soda configuration\n  schema [path...] [-s]                 Emit the machine-readable command catalog\n  doctor [fix]                          Check repository health\n  report <create|inspect>               Create or inspect a diagnostic bundle\n  recovery [scan|export|import|fix]     Inspect or repair stale checkout state\n  repair [-n] [-p]                      Repair the default stream from upstream\n  sidequest <verb> [name]               Manage sidequest worktrees\n  rewind",
        );

        let expected = expected.replace(
            "merge continue                        Finalize a resolved stream merge\n          merge abort",
            "merge continue                        Finalize a resolved stream merge\n  merge abort",
        );

        let short = render(["-h"]);
        let long = render(["--help"]);
        assert_eq!(short.exit_code, SUCCESS_EXIT_CODE);
        assert!(short.stdout.starts_with("Usage:\n  sd [options] [command]"));
        assert!(short.stdout.contains("Run 'sd help <command>' for details"));
        assert_eq!(long.exit_code, INVALID_INPUT_EXIT_CODE);
        assert!(long.stdout.contains("public flag --help is not allowed"));
        assert!(!expected.is_empty());
    }

    #[test]
    fn sidequest_command_requires_a_verb() {
        let output = render(["sidequest"]);
        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert!(output.stdout.contains("missing sidequest verb"));
    }

    #[test]
    fn quality_shelf_preserves_sibling_chunk_owner() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open shelf chunk repository");
        let head_blob = git
            .head()
            .required("read shelf chunk HEAD")
            .peel_to_commit()
            .required("read shelf chunk commit")
            .tree()
            .required("read shelf chunk tree")
            .get_path(Path::new("src/main.rs"))
            .required("read shelf chunk HEAD file")
            .id();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert_success(&render_at(root, ["change", "sibling"]), "change");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open shelf chunk workspace");
        let opened = OpenedFile {
            workspace_path: "src/main.rs".to_owned(),
            depot_path: "//depot/src/main.rs".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: head_blob.to_string(),
            opened_at: "seed".to_owned(),
            auto: None,
            moved_from: None,
        };
        context
            .store
            .open_file("feature", opened.clone(), "seed")
            .required("open feature shelf chunk");
        let mut pending = context
            .store
            .read("seed")
            .required("read shelf chunk pending state");
        pending.changelists.insert(
            "sibling".to_owned(),
            PendingChangelist {
                description: "Sibling shelf work".to_owned(),
                files: vec![opened],
                created_at: "seed".to_owned(),
                updated_at: "seed".to_owned(),
                blocks: None,
            },
        );
        pending.chunk_ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![
                ChunkAssignment {
                    head_start: 0,
                    head_lines: 1,
                    cl: "feature".to_owned(),
                    sig: None,
                },
                ChunkAssignment {
                    head_start: 2,
                    head_lines: 1,
                    cl: "sibling".to_owned(),
                    sig: None,
                },
            ],
        )]));
        sidecar::write_pending(&context.store.pending_path(), &pending)
            .required("write shelf chunk ownership");
        fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write shelf chunk worktree");

        let saved = assert_success(&render_at(root, ["shelf", "save", "feature"]), "shelf save");
        let shelf_id = saved["data"][0]["id"]
            .as_str()
            .required("read shelf chunk id");
        let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
        let archive = crate::shelf::read_shelf_archive(&paths, shelf_id)
            .required("read shelved chunk archive");
        assert_eq!(
            archive.files[0].changed.as_deref(),
            Some(b"A\nb\nc\n".as_slice())
        );
        assert_eq!(
            archive.files[0].original.as_deref(),
            Some(b"a\nb\nc\n".as_slice())
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read remaining sibling worktree"),
            b"a\nb\nC\n"
        );

        let persisted = context
            .store
            .read("verify")
            .required("read persisted shelf chunk state");
        assert!(!persisted
            .changelists
            .get("feature")
            .is_some_and(|changelist| !changelist.files.is_empty()));
        assert!(persisted
            .changelists
            .get("sibling")
            .is_some_and(|changelist| !changelist.files.is_empty()));
        assert_eq!(
            persisted
                .chunk_ownership
                .as_ref()
                .and_then(|ownership| ownership.get("//depot/src/main.rs"))
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn shelf_save_list_show_delete_command_lifecycle() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open shelf test workspace");
        let git = Repository::open(root).required("open shelf test repository");
        let head = git
            .head()
            .required("read shelf test HEAD")
            .peel_to_commit()
            .required("read shelf test commit")
            .tree()
            .required("read shelf test tree");
        let head_blob = head
            .get_path(Path::new("src/main.rs"))
            .required("read shelf test file")
            .id()
            .to_string();
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head_blob.clone(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open shelf test file");
        fs::write(root.join("src/main.rs"), b"a\nshelved\nc\n").required("change shelf test file");

        let saved = assert_success(&render_at(root, ["shelf", "save", "feature"]), "shelf save");
        let saved_record = &saved["data"][0];
        assert_eq!(saved_record["action"], "shelved");
        assert_eq!(saved_record["sourceCl"], "feature");
        assert_eq!(saved_record["fileCount"], 1);
        let shelf_id = saved_record["id"]
            .as_str()
            .required("read saved shelf id")
            .to_owned();

        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read restored shelf file"),
            b"a\nb\nc\n"
        );
        let pending = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen shelf test workspace")
            .store
            .read("verify")
            .required("read shelf test pending state");
        assert!(pending
            .changelists
            .get("feature")
            .is_none_or(|changelist| changelist.files.is_empty()));

        let listed = assert_success(&render_at(root, ["shelf", "list"]), "shelf list");
        assert_eq!(
            listed["data"].as_array().required("read shelf list").len(),
            1
        );
        assert_eq!(listed["data"][0]["id"], shelf_id);
        assert_eq!(listed["data"][0]["sourceCl"], "feature");
        assert_eq!(listed["data"][0]["fileCount"], 1);

        let shown = assert_success(
            &render_at(root, ["shelf", "show", shelf_id.as_str()]),
            "shelf show",
        );
        assert_eq!(
            shown["data"].as_array().required("read shelf show").len(),
            1
        );
        assert_eq!(shown["data"][0]["id"], shelf_id);
        assert_eq!(shown["data"][0]["sourceCl"], "feature");
        assert_eq!(shown["data"][0]["path"], "src/main.rs");
        assert_eq!(shown["data"][0]["action"], "edit");
        assert_eq!(shown["data"][0]["type"], "text");

        let dry_run = assert_success(
            &render_at(
                root,
                ["shelf", "restore", shelf_id.as_str(), "-n", "-d", "preview"],
            ),
            "shelf restore",
        );
        assert_eq!(dry_run["data"][0]["dryRun"], true);
        assert_eq!(dry_run["data"][0]["explain"], true);
        assert_eq!(dry_run["data"][0]["force"], false);
        assert_eq!(dry_run["data"][0]["id"], shelf_id);
        assert_eq!(dry_run["data"][0]["cl"], "default");
        assert_eq!(dry_run["data"][0]["inferred"], false);
        assert_eq!(dry_run["data"][0]["fileCount"], 1);
        assert_eq!(dry_run["data"][0]["paths"], json!(["src/main.rs"]));
        assert_eq!(dry_run["data"][0]["plan"][0]["path"], "src/main.rs");
        assert_eq!(dry_run["data"][0]["plan"][0]["action"], "edit");
        assert_eq!(dry_run["data"][0]["plan"][0]["outcome"], "clean-write");
        assert_eq!(
            dry_run["data"][0]["plan"][0]["reason"],
            "planned clean-write src/main.rs into default"
        );
        assert_eq!(dry_run["data"][0]["conflictCount"], 0);
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read dry-run shelf file"),
            b"a\nb\nc\n"
        );
        let invalid_explain = render_at(
            root,
            ["shelf", "restore", shelf_id.as_str(), "-d", "preview"],
        );
        assert_invalid(&invalid_explain, "shelf");
        assert_eq!(
            json_output(&invalid_explain)["error"],
            "soda: -d <text> requires -n."
        );

        let kept = assert_success(
            &render_at(
                root,
                [
                    "shelf",
                    "restore",
                    shelf_id.as_str(),
                    "-k",
                    "-c",
                    "restored",
                ],
            ),
            "shelf restore",
        );
        assert_eq!(kept["data"][0]["path"], "src/main.rs");
        assert_eq!(kept["data"][0]["action"], "edit");
        assert_eq!(kept["data"][0]["cl"], "restored");
        assert_eq!(kept["data"][0]["id"], shelf_id);
        assert_eq!(kept["data"][0]["inferred"], false);
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read kept shelf file"),
            b"a\nshelved\nc\n"
        );
        let kept_pending = crate::workspace_init::cli_workspace(root, "verify-kept")
            .required("reopen kept shelf workspace")
            .store
            .read("verify-kept")
            .required("read kept shelf pending state");
        assert_eq!(
            kept_pending
                .changelists
                .get("restored")
                .required("read restored target changelist")
                .files
                .len(),
            1
        );
        assert_eq!(
            kept_pending
                .changelists
                .get("restored")
                .required("read restored target changelist")
                .files[0]
                .have_rev,
            head_blob
        );

        let popped = assert_success(&render_at(root, ["shelf", "restore"]), "shelf restore");
        assert_eq!(popped["data"][0]["path"], "src/main.rs");
        assert_eq!(popped["data"][0]["action"], "edit");
        assert_eq!(popped["data"][0]["cl"], "default");
        assert_eq!(popped["data"][0]["id"], shelf_id);
        assert_eq!(popped["data"][0]["inferred"], true);
        let listed_after_restore =
            assert_success(&render_at(root, ["shelf", "list"]), "shelf list");
        assert_eq!(
            listed_after_restore["data"]
                .as_array()
                .required("read empty shelf list after restore")
                .len(),
            0
        );

        let repository = TestRepository::new();
        let force_root = repository.path.as_path();
        assert_success(&render_at(force_root, ["change", "feature"]), "change");
        let force_context = crate::workspace_init::cli_workspace(force_root, "seed-force")
            .required("open force shelf workspace");
        let force_git = Repository::open(force_root).required("open force shelf repository");
        let force_head_blob = force_git
            .head()
            .required("read force shelf HEAD")
            .peel_to_commit()
            .required("read force shelf commit")
            .tree()
            .required("read force shelf tree")
            .get_path(Path::new("src/main.rs"))
            .required("read force shelf file")
            .id()
            .to_string();
        force_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: force_head_blob,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open force shelf file");
        fs::write(force_root.join("src/main.rs"), b"a\nforced-shelf\nc\n")
            .required("change force shelf file");
        let force_saved = assert_success(
            &render_at(force_root, ["shelf", "save", "feature"]),
            "shelf save",
        );
        let force_id = force_saved["data"][0]["id"]
            .as_str()
            .required("read force shelf id")
            .to_owned();
        fs::write(force_root.join("src/main.rs"), b"local-wip\n")
            .required("write force local work");
        let refused = render_at(force_root, ["shelf", "restore", force_id.as_str()]);
        assert_failed(&refused, "shelf");
        assert_eq!(
            fs::read(force_root.join("src/main.rs")).required("read refused force file"),
            b"local-wip\n"
        );
        let forced_refusal = render_at(
            force_root,
            ["shelf", "restore", force_id.as_str(), "-f", "-k"],
        );
        assert_failed(&forced_refusal, "shelf");
        assert_eq!(
            fs::read(force_root.join("src/main.rs")).required("read refused forced shelf file"),
            b"local-wip\n"
        );

        let deleted = assert_success(
            &render_at(force_root, ["shelf", "delete", force_id.as_str()]),
            "shelf delete",
        );
        assert_eq!(deleted["data"][0]["id"], force_id);
        assert_eq!(deleted["data"][0]["deleted"], true);
        let listed_after_delete =
            assert_success(&render_at(force_root, ["shelf", "list"]), "shelf list");
        assert_eq!(
            listed_after_delete["data"]
                .as_array()
                .required("read empty shelf list")
                .len(),
            0
        );
    }

    #[test]
    fn history_command_returns_newest_first_submitted_commits_and_rejects_invalid_arity() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .required("test clock is before Unix epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("soda-history-command-{unique}"));
        fs::create_dir_all(&path).required("create history test repository");
        let repository = TestRepository { path };
        let root = repository.path.as_path();
        let git = Repository::init(root).required("initialize history test repository");
        let mut index = git.index().required("read history test index");
        let tree_id = index.write_tree().required("write history test tree");
        let tree = git.find_tree(tree_id).required("find history test tree");

        let first_signature = Signature::new(
            "History One",
            "history-one@example.invalid",
            &Time::new(1_700_000_000, 0),
        )
        .required("create history first signature");
        let first = git
            .commit(
                Some("HEAD"),
                &first_signature,
                &first_signature,
                "first submitted change",
                &tree,
                &[],
            )
            .required("create history first commit");
        let first_parent = git.find_commit(first).required("read history first commit");
        let second_signature = Signature::new(
            "History Two",
            "history-two@example.invalid",
            &Time::new(1_700_000_600, 0),
        )
        .required("create history second signature");
        let second = git
            .commit(
                Some("HEAD"),
                &second_signature,
                &second_signature,
                "second submitted change",
                &tree,
                &[&first_parent],
            )
            .required("create history second commit");

        let output = assert_success(&render_at(root, ["history"]), "history");
        assert_eq!(
            output["data"],
            json!({
                "streams": [{
                    "name": "default",
                    "current": true,
                    "ahead": 0,
                    "commits": [],
                }],
                "submitted": [
                    {
                        "cl": second.to_string(),
                        "date": "2023-11-14T22:23:20.000Z",
                        "user": "History Two",
                        "description": "second submitted change",
                    },
                    {
                        "cl": first.to_string(),
                        "date": "2023-11-14T22:13:20.000Z",
                        "user": "History One",
                        "description": "first submitted change",
                    },
                ],
            })
        );
        let limited = assert_success(&render_at(root, ["history", "-m", "1"]), "history");
        assert_eq!(
            limited["data"]["submitted"],
            json!([{
                "cl": second.to_string(),
                "date": "2023-11-14T22:23:20.000Z",
                "user": "History Two",
                "description": "second submitted change",
            }])
        );
        let invalid = render_at(root, ["history", "extra"]);
        assert_invalid(&invalid, "history");
        assert_eq!(
            json_output(&invalid)["error"],
            "soda: too many arguments for 'history'. Expected 0 arguments but got 1."
        );
    }

    #[test]
    fn history_command_reports_current_named_stream_commits_without_initializing_workspace() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open stream history repository");
        let first = git
            .head()
            .required("read stream history HEAD")
            .target()
            .required("stream history HEAD has a target");
        let first_commit = git
            .find_commit(first)
            .required("read stream history first commit");
        let mut index = git.index().required("read stream history index");
        let tree_id = index
            .write_tree()
            .required("write stream history second tree");
        let tree = git
            .find_tree(tree_id)
            .required("find stream history second tree");
        let signature = Signature::new(
            "Stream Author",
            "stream@example.invalid",
            &Time::new(1_700_001_200, 0),
        )
        .required("create stream history signature");
        let second = git
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "named stream change",
                &tree,
                &[&first_commit],
            )
            .required("create stream history second commit");

        let streams_path = root.join(".sd").join("streams.json");
        let streams = format!(
            r#"{{
  "schemaVersion": 4,
  "streams": {{
    "default": {{}},
    "feature": {{"tip": "{second}", "baseSha": "{first}"}}
  }},
  "current": {{"main": "feature"}}
}}"#
        );
        fs::create_dir_all(streams_path.parent().required("stream state parent"))
            .required("create stream state directory");
        fs::write(&streams_path, &streams).required("write stream state");

        let output = assert_success(&render_at(root, ["history"]), "history");
        assert_eq!(
            output["data"]["streams"],
            json!([{
                "name": "feature",
                "current": true,
                "ahead": 1,
                "commits": [{
                    "sha": second.to_string(),
                    "subject": "named stream change",
                }],
            }, {
                "name": "default",
                "current": false,
                "ahead": 0,
                "commits": [],
            }])
        );
        assert_eq!(
            fs::read(&streams_path).required("read unchanged stream state"),
            streams.as_bytes()
        );
    }

    #[test]
    fn unsubmit_single_tip_reopens_changed_paths_and_moves_head() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open unsubmit repository");
        let parent = git
            .head()
            .required("read unsubmit parent")
            .target()
            .required("unsubmit parent has a target");

        fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write unsubmit change");
        let mut index = git.index().required("read unsubmit index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage unsubmit change");
        let tree_id = index.write_tree().required("write unsubmit tree");
        index.write().required("persist unsubmit index");
        let tree = git.find_tree(tree_id).required("find unsubmit tree");
        let signature = Signature::new(
            "Unsubmit Author",
            "unsubmit@example.invalid",
            &Time::new(1_700_010_000, 0),
        )
        .required("create unsubmit signature");
        let old_tip = git
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "unsubmit target",
                &tree,
                &[&git
                    .find_commit(parent)
                    .required("read unsubmit parent commit")],
            )
            .required("create unsubmit target");

        let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
        assert_eq!(output["data"]["oldTip"], old_tip.to_string());
        assert_eq!(output["data"]["newTip"], parent.to_string());
        assert_eq!(output["data"]["parent"], parent.to_string());
        assert_eq!(
            output["data"]["reopened"],
            json!({
                "add": 0,
                "edit": 1,
                "delete": 0,
                "total": 1,
            })
        );
        let head = Repository::open(root)
            .required("reopen unsubmit repository")
            .head()
            .required("read unsubmit result head")
            .target()
            .required("unsubmit result head has a target");
        assert_eq!(head, parent);
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read unsubmit worktree"),
            b"a\nB\nc\n"
        );
        let workspace = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen completed unsubmit workspace");
        assert!(!workspace
            .store
            .lock_path()
            .join("unsubmit-transaction.json")
            .exists());
        let recovery_ref = output["data"]["recoveryRef"]
            .as_str()
            .required("unsubmit recovery ref");
        assert_eq!(
            Repository::open(root)
                .required("reopen repository for unsubmit recovery")
                .find_reference(recovery_ref)
                .required("read unsubmit recovery ref")
                .target(),
            Some(old_tip)
        );
        let pending = workspace
            .store
            .read("verify")
            .required("read completed unsubmit pending state");
        let changelist = output["data"]["changelist"]
            .as_str()
            .required("unsubmit changelist");
        assert_eq!(pending.changelists[changelist].files.len(), 1);
        assert_eq!(pending.changelists[changelist].files[0].action, "edit");
        assert_eq!(
            sidecar::read_state(
                &workspace.store.lock_path().join("state.json"),
                WorkspaceState {
                    version: STATE_VERSION,
                    last_known_head: None,
                    last_reconcile_at: None,
                    stale_checkout: None,
                },
            )
            .value
            .last_known_head,
            Some(parent.to_string())
        );
    }

    #[test]
    fn unsubmit_resumes_existing_prepared_transaction() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open unsubmit recovery repository");
        let parent = git
            .head()
            .required("read unsubmit recovery parent")
            .target()
            .required("unsubmit recovery parent has a target");
        let parent_commit = git
            .find_commit(parent)
            .required("read unsubmit recovery parent commit");
        let signature = Signature::now("Soda Recovery", "soda-recovery@example.invalid")
            .required("create unsubmit recovery signature");
        let old_tip = git
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "unsubmit recovery target",
                &parent_commit.tree().required("read unsubmit recovery tree"),
                &[&parent_commit],
            )
            .required("create unsubmit recovery target");
        let target_ref = git
            .head()
            .required("read unsubmit recovery target ref")
            .name()
            .required("unsubmit recovery target ref has a name")
            .to_owned();
        let recovery_ref = "refs/sd/recovery/unsubmit/seed-operation";
        git.reference(recovery_ref, old_tip, true, "seed unsubmit recovery ref")
            .required("write unsubmit recovery ref");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open unsubmit recovery workspace");
        let transaction = json!({
            "version": 1,
            "operationId": "seed-operation",
            "targetRef": target_ref,
            "stream": null,
            "oldTip": old_tip.to_string(),
            "parent": parent.to_string(),
            "expected": [],
            "changelist": "unsubmit-seed-operation",
            "recoveryRef": recovery_ref,
            "phase": "prepared",
            "createdAt": "seed",
            "updatedAt": "seed"
        });
        fs::write(
            context.store.lock_path().join("unsubmit-transaction.json"),
            serde_json::to_vec(&transaction).required("serialize recovery transaction"),
        )
        .required("write recovery transaction");

        let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
        assert_eq!(output["data"]["oldTip"], old_tip.to_string());
        assert_eq!(output["data"]["newTip"], parent.to_string());
        assert_eq!(
            Repository::open(root)
                .required("reopen unsubmit recovery repository")
                .head()
                .required("read resumed unsubmit head")
                .target(),
            Some(parent)
        );
        assert!(!context
            .store
            .lock_path()
            .join("unsubmit-transaction.json")
            .exists());
    }

    #[test]
    fn unsubmit_resumes_after_state_update_without_duplicate_pending() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, "state-updated");

        let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
        assert_eq!(output["data"]["oldTip"], old_tip.to_string());
        assert_eq!(output["data"]["newTip"], parent.to_string());
        assert!(!transaction_path.exists());

        let context = crate::workspace_init::cli_workspace(root, "verify")
            .required("open resumed state workspace");
        let pending = context
            .store
            .read("verify")
            .required("read resumed state pending");
        let changelist = output["data"]["changelist"]
            .as_str()
            .required("resumed state changelist");
        assert_eq!(pending.changelists[changelist].files.len(), 1);
        assert_eq!(pending.changelists[changelist].files[0].action, "edit");
    }

    #[test]
    fn unsubmit_resumes_after_each_intermediate_phase() {
        for phase in ["ref-moved", "index-restored", "pending-recorded"] {
            let repository = TestRepository::new();
            let root = repository.path.as_path();
            let (parent, old_tip, transaction_path) =
                seed_changed_unsubmit_transaction(&repository, phase);

            let output = assert_success(&render_at(root, ["unsubmit"]), "unsubmit");
            assert_eq!(output["data"]["oldTip"], old_tip.to_string());
            assert_eq!(output["data"]["newTip"], parent.to_string());
            assert!(!transaction_path.exists());
            assert_eq!(
                Repository::open(root)
                    .required("reopen intermediate recovery repository")
                    .head()
                    .required("read intermediate recovery head")
                    .target(),
                Some(parent)
            );
        }
    }

    #[test]
    fn unsubmit_recovery_refuses_worktree_drift() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, "prepared");
        fs::write(root.join("src/main.rs"), b"drift\n").required("write recovery drift");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("worktree drift error")
            .contains("src/main.rs"));
        assert_eq!(
            Repository::open(root)
                .required("reopen worktree drift repository")
                .head()
                .required("read worktree drift head")
                .target(),
            Some(old_tip)
        );
        assert_ne!(parent, old_tip);
        assert!(transaction_path.exists());
    }

    #[test]
    fn unsubmit_recovery_refuses_index_drift() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, "index-restored");
        let git = Repository::open(root).required("open index drift repository");
        let mut index = git.index().required("read index drift index");
        index
            .remove_path(Path::new("src/main.rs"))
            .required("remove index drift path");
        index.write().required("write index drift index");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("index drift error")
            .contains("index no longer matches"));
        assert_eq!(
            Repository::open(root)
                .required("reopen index drift repository")
                .head()
                .required("read index drift head")
                .target(),
            Some(parent)
        );
        assert_ne!(parent, old_tip);
        assert!(transaction_path.exists());
    }

    #[test]
    fn unsubmit_recovery_refuses_ref_moved_worktree_drift_before_index_restore() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, "ref-moved");
        fs::write(root.join("src/main.rs"), b"drift\n").required("write ref-moved recovery drift");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("ref-moved drift error")
            .contains("src/main.rs"));
        assert_eq!(
            Repository::open(root)
                .required("reopen ref-moved drift repository")
                .head()
                .required("read ref-moved drift head")
                .target(),
            Some(parent)
        );
        assert_ne!(parent, old_tip);
        assert!(transaction_path.exists());
    }

    #[test]
    fn unsubmit_recovery_refuses_workspace_state_drift() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let (parent, old_tip, transaction_path) =
            seed_changed_unsubmit_transaction(&repository, "state-updated");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open state drift workspace");
        sidecar::write_state(
            &context.store.lock_path().join("state.json"),
            &WorkspaceState {
                version: STATE_VERSION,
                last_known_head: Some("1111111111111111111111111111111111111111".to_owned()),
                last_reconcile_at: Some("drift".to_owned()),
                stale_checkout: None,
            },
        )
        .required("write state drift");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("state drift error")
            .contains("completed unsubmit transaction"));
        assert_eq!(
            Repository::open(root)
                .required("reopen state drift repository")
                .head()
                .required("read state drift head")
                .target(),
            Some(parent)
        );
        assert_ne!(parent, old_tip);
        assert!(transaction_path.exists());
    }

    #[test]
    fn unsubmit_range_reopens_unpublished_commits_to_the_upstream_merge_base() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open range unsubmit repository");
        let initial = git
            .head()
            .required("read range unsubmit initial HEAD")
            .target()
            .required("range unsubmit initial HEAD has a target");
        let head_ref = git
            .head()
            .required("read range unsubmit branch")
            .name()
            .required("range unsubmit branch has a name")
            .to_owned();
        let branch_name = head_ref
            .strip_prefix("refs/heads/")
            .required("range unsubmit local branch name");
        let remote_path = root.with_file_name(format!(
            "{}-remote",
            root.file_name()
                .and_then(|name| name.to_str())
                .required("range unsubmit repository name")
        ));
        Repository::clone(
            root.to_str().required("range unsubmit source path"),
            &remote_path,
        )
        .required("clone range unsubmit upstream");
        let mut config = git.config().required("read range unsubmit config");
        config
            .set_str(
                "remote.origin.url",
                remote_path.to_str().required("range unsubmit remote path"),
            )
            .required("configure range unsubmit remote URL");
        config
            .set_str("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*")
            .required("configure range unsubmit fetch refspec");
        config
            .set_str(&format!("branch.{branch_name}.remote"), "origin")
            .required("configure range unsubmit remote");
        config
            .set_str(
                &format!("branch.{branch_name}.merge"),
                &format!("refs/heads/{branch_name}"),
            )
            .required("configure range unsubmit merge branch");

        let upstream_ref = format!("refs/remotes/origin/{branch_name}");
        let discovered = GitRepository::discover(root).required("discover range unsubmit remote");
        let initial_refspec =
            format!("+refs/heads/{branch_name}:refs/remotes/origin/{branch_name}");
        assert_eq!(
            discovered
                .fetch_remote("origin", &[initial_refspec.as_str()])
                .required("fetch initial range unsubmit upstream"),
            Some(initial)
        );
        drop(discovered);

        let first = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        let second = commit_child(&git, root, "src/main.rs", b"a\nB\nC\n");
        assert_ne!(first, second);

        let remote_git = Repository::open(&remote_path).required("open range unsubmit upstream");
        let remote_tip = commit_child(&remote_git, &remote_path, "src/upstream.txt", b"upstream\n");
        assert_ne!(remote_tip, initial);
        assert_eq!(
            Repository::open(root)
                .required("reopen stale range unsubmit repository")
                .find_reference(&upstream_ref)
                .required("read stale range unsubmit upstream")
                .target(),
            Some(initial)
        );

        let before_git =
            Repository::open(root).required("reopen range unsubmit preview repository");
        let before_head = before_git
            .head()
            .required("read range unsubmit preview branch")
            .target()
            .required("range unsubmit preview branch has a target");
        let before_index = before_git
            .index()
            .required("read range unsubmit preview index")
            .write_tree()
            .required("write range unsubmit preview index tree");
        let before_worktree =
            fs::read(root.join("src/main.rs")).required("read range unsubmit preview worktree");
        let before_context =
            crate::workspace_init::cli_workspace(root, "verify").required("open range workspace");
        let read_optional = |path: &Path, label: &str| match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => panic!("{label}: {error:?}"),
        };
        let pending_path = before_context.store.pending_path();
        let state_path = before_context.store.lock_path().join("state.json");
        let transaction_path = before_context
            .store
            .lock_path()
            .join("unsubmit-transaction.json");
        let pending_before = read_optional(&pending_path, "read range preview pending");
        let state_before = read_optional(&state_path, "read range preview state");
        let transaction_before = read_optional(&transaction_path, "read range preview transaction");

        let preview = assert_success(&render_at(root, ["unsubmit", "-a", "-n"]), "unsubmit");
        assert_eq!(preview["data"]["mode"], "range");
        assert_eq!(preview["data"]["dryRun"], true);
        assert_eq!(preview["data"]["oldTip"], second.to_string());
        assert_eq!(preview["data"]["base"], initial.to_string());
        assert_eq!(preview["data"]["newTip"], Value::Null);
        let preview_git = Repository::open(root).required("reopen range preview repository");
        assert_eq!(
            preview_git
                .head()
                .required("read range preview HEAD")
                .target(),
            Some(before_head)
        );
        assert_eq!(
            preview_git
                .find_reference(&head_ref)
                .required("read range preview branch ref")
                .target(),
            Some(before_head)
        );
        assert_eq!(
            preview_git
                .index()
                .required("read range preview index after")
                .write_tree()
                .required("write range preview index tree after"),
            before_index
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read range preview worktree after"),
            before_worktree
        );
        assert_eq!(
            preview_git
                .find_reference(&upstream_ref)
                .required("read refreshed range unsubmit upstream")
                .target(),
            Some(remote_tip)
        );
        let after_context =
            crate::workspace_init::cli_workspace(root, "verify").required("reopen range workspace");
        assert_eq!(
            read_optional(
                &after_context.store.pending_path(),
                "read range preview pending after"
            ),
            pending_before
        );
        assert_eq!(
            read_optional(
                &after_context.store.lock_path().join("state.json"),
                "read range preview state after"
            ),
            state_before
        );
        assert_eq!(
            read_optional(
                &after_context
                    .store
                    .lock_path()
                    .join("unsubmit-transaction.json"),
                "read range preview transaction after"
            ),
            transaction_before
        );

        let output = assert_success(&render_at(root, ["unsubmit", "-a"]), "unsubmit");
        assert_eq!(output["data"]["mode"], "range");
        assert_eq!(output["data"]["oldTip"], second.to_string());
        assert_eq!(output["data"]["newTip"], initial.to_string());
        assert_eq!(output["data"]["removedCommits"], 2);
        assert_eq!(output["data"]["reopened"]["edit"], 1);
        assert_eq!(output["data"]["reopened"]["total"], 1);

        let reopened = Repository::open(root).required("reopen range unsubmit repository");
        assert_eq!(
            reopened
                .head()
                .required("read range unsubmit result HEAD")
                .target(),
            Some(initial)
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read range unsubmit worktree"),
            b"a\nB\nC\n"
        );
        let context =
            crate::workspace_init::cli_workspace(root, "verify").required("open range workspace");
        let pending = sidecar::read_pending(
            &context.store.lock_path().join("pending.json"),
            default_pending_state("verify".to_owned()),
        )
        .required("read range unsubmit pending")
        .0;
        let changelist = output["data"]["changelist"]
            .as_str()
            .required("range unsubmit changelist");
        assert_eq!(
            pending.changelists[changelist].files[0].workspace_path,
            "src/main.rs"
        );
        assert!(!context
            .store
            .lock_path()
            .join("unsubmit-transaction.json")
            .exists());
        fs::remove_dir_all(remote_path).required("remove range unsubmit upstream");
    }

    #[test]
    fn unsubmit_refuses_existing_opened_files_before_git_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed").required("open workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open pending file");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("opened-file error")
            .contains("opened file"));
    }

    #[test]
    fn unsubmit_refuses_dirty_worktree() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open dirty unsubmit repository");
        commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        fs::write(root.join("src/main.rs"), b"dirty\n").required("write dirty worktree");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("dirty-worktree error")
            .contains("changes block unsubmit"));
    }

    #[test]
    fn unsubmit_refuses_detached_head() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open detached unsubmit repository");
        let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        git.set_head_detached(old_tip)
            .required("detach unsubmit repository");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("detached-head error")
            .contains("detached HEAD"));
    }

    #[test]
    fn unsubmit_refuses_root_commit() {
        let repository = TestRepository::new();
        let output = assert_failed(
            &render_at(repository.path.clone(), ["unsubmit"]),
            "unsubmit",
        );
        assert!(output["error"]
            .as_str()
            .required("root-commit error")
            .contains("root commit"));
    }

    #[test]
    fn unsubmit_refuses_merge_commit() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open merge unsubmit repository");
        let first_parent = git
            .head()
            .required("read merge unsubmit root")
            .target()
            .required("merge unsubmit root has a target");
        let signature = Signature::new(
            "Merge Author",
            "merge@example.invalid",
            &Time::new(1_700_030_000, 0),
        )
        .required("create merge unsubmit signature");
        let root_tree = git
            .find_commit(first_parent)
            .required("find merge unsubmit root commit")
            .tree()
            .required("read merge unsubmit root tree");
        let side_tip = git
            .commit(
                Some("refs/heads/unsubmit-side"),
                &signature,
                &signature,
                "unsubmit side",
                &root_tree,
                &[&git
                    .find_commit(first_parent)
                    .required("read merge unsubmit side parent")],
            )
            .required("create merge unsubmit side commit");
        drop(root_tree);
        let first_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        let first_tree = git
            .find_commit(first_tip)
            .required("find merge unsubmit first parent")
            .tree()
            .required("read merge unsubmit first parent tree");
        git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "unsubmit merge",
            &first_tree,
            &[
                &git.find_commit(first_tip)
                    .required("read merge unsubmit first parent commit"),
                &git.find_commit(side_tip)
                    .required("read merge unsubmit second parent commit"),
            ],
        )
        .required("create merge unsubmit commit");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("merge-commit error")
            .contains("merge commit"));
    }

    #[test]
    fn unsubmit_refuses_published_tip() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open published unsubmit repository");
        let old_tip = commit_child(&git, root, "src/main.rs", b"a\nB\nc\n");
        git.reference(
            "refs/remotes/origin/main",
            old_tip,
            false,
            "publish unsubmit tip",
        )
        .required("create published unsubmit remote ref");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("published-tip error")
            .contains("published or reachable"));
    }

    #[test]
    fn unsubmit_refuses_invalid_existing_transaction() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open transaction workspace");
        let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
        fs::write(
            &transaction_path,
            br#"{
                "version": 1,
                "operationId": "existing-operation",
                "targetRef": "refs/heads/master",
                "stream": null,
                "oldTip": "0000000000000000000000000000000000000000",
                "parent": "0000000000000000000000000000000000000000",
                "expected": [],
                "changelist": "unsubmit-existing",
                "recoveryRef": "refs/sd/recovery/unsubmit/existing-operation",
                "phase": "prepared",
                "createdAt": "seed",
                "updatedAt": "seed"
            }"#,
        )
        .required("write existing unsubmit transaction");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("invalid-transaction error")
            .contains("drifted"));
    }

    #[test]
    fn unsubmit_refuses_active_merge_transaction() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open merge transaction workspace");
        let merge_path = context.store.lock_path().join("merge-transaction.json");
        fs::write(&merge_path, b"{}").required("write active merge transaction");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("active-merge error")
            .contains("merge transaction is in progress"));
    }

    #[test]
    fn unsubmit_refuses_unsupported_transaction_version() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open version workspace");
        let transaction_path = context.store.lock_path().join("unsubmit-transaction.json");
        fs::write(&transaction_path, br#"{"version":2}"#)
            .required("write unsupported unsubmit transaction");

        let output = assert_failed(&render_at(root, ["unsubmit"]), "unsubmit");
        assert!(output["error"]
            .as_str()
            .required("unsupported-version error")
            .contains("unsupported unsubmit transaction version"));
    }

    #[test]
    fn filelog_command_returns_newest_first_file_revisions_and_rejects_invalid_arity() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open filelog test repository");
        let initial = git
            .head()
            .required("read filelog test HEAD")
            .peel_to_commit()
            .required("read filelog test parent");

        fs::write(root.join("src/history.txt"), b"one\n").required("write filelog history");
        let mut index = git.index().required("read filelog first index");
        index
            .add_path(Path::new("src/history.txt"))
            .required("stage filelog history");
        let first_tree_id = index.write_tree().required("write filelog first tree");
        index.write().required("persist filelog first index");
        let first_tree = git
            .find_tree(first_tree_id)
            .required("find filelog first tree");
        let first_signature = Signature::new(
            "Soda Test",
            "soda-test@example.invalid",
            &Time::new(1_700_000_000, 0),
        )
        .required("create filelog first signature");
        let first = git
            .commit(
                Some("HEAD"),
                &first_signature,
                &first_signature,
                "add history file",
                &first_tree,
                &[&initial],
            )
            .required("create filelog first commit");

        fs::write(root.join("src/history.txt"), b"two\n").required("update filelog history");
        let mut index = git.index().required("read filelog second index");
        index
            .add_path(Path::new("src/history.txt"))
            .required("stage filelog update");
        let second_tree_id = index.write_tree().required("write filelog second tree");
        index.write().required("persist filelog second index");
        let second_tree = git
            .find_tree(second_tree_id)
            .required("find filelog second tree");
        let first_parent = git.find_commit(first).required("read filelog first commit");
        let second_signature = Signature::new(
            "Soda Test",
            "soda-test@example.invalid",
            &Time::new(1_700_000_600, 0),
        )
        .required("create filelog second signature");
        let second = git
            .commit(
                Some("HEAD"),
                &second_signature,
                &second_signature,
                "update history file",
                &second_tree,
                &[&first_parent],
            )
            .required("create filelog second commit");

        let output = assert_success(&render_at(root, ["filelog", "src/history.txt"]), "filelog");
        assert_eq!(
            output["data"],
            json!({
                "files": [{
                    "path": "src/history.txt",
                    "revisions": [
                        {
                            "cl": second.to_string(),
                            "date": "2023-11-14T22:23:20.000Z",
                            "description": "update history file",
                        },
                        {
                            "cl": first.to_string(),
                            "date": "2023-11-14T22:13:20.000Z",
                            "description": "add history file",
                        },
                    ],
                }],
            })
        );
        assert_invalid(&render_at(root, ["filelog"]), "filelog");
        assert_invalid(
            &render_at(root, ["filelog", "src/history.txt", "extra"]),
            "filelog",
        );
    }

    #[test]
    fn conflicts_command_returns_sorted_native_whole_file_conflicts() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open conflicts test repository");
        let base = git.blob(b"base\n").required("create base conflict blob");
        let ours = git.blob(b"ours\n").required("create ours conflict blob");
        let theirs = git
            .blob(b"theirs\n")
            .required("create theirs conflict blob");
        let mut index = git.index().required("read conflicts test index");
        let path = Path::new("conflict.txt");
        index
            .remove_path(path)
            .required("remove stage zero conflict entry");
        for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
            index
                .add(&IndexEntry {
                    ctime: IndexTime::new(0, 0),
                    mtime: IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: 0o100644,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id: oid,
                    flags: (stage << 12) as u16,
                    flags_extended: 0,
                    path: path.as_os_str().as_encoded_bytes().to_vec(),
                })
                .required("add conflict index entry");
        }
        index.write().required("write conflicts test index");

        let value = assert_success(&render_at(root, ["conflicts"]), "conflicts");

        assert_eq!(
            value["data"],
            serde_json::json!([{
                "path": "conflict.txt",
                "cls": [],
                "currentRef": null,
                "otherRef": null,
                "base": "YmFzZQo=",
                "ours": "b3Vycwo=",
                "theirs": "dGhlaXJzCg==",
            }])
        );
        assert!(!root.join(".sd").exists());
        assert_invalid(&render_at(root, ["conflicts", "extra"]), "conflicts");
    }

    #[test]
    fn resolve_current_index_conflict_selects_ours_and_clears_conflict() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open resolve test repository");
        let base = git.blob(b"base\n").required("create resolve base blob");
        let ours = git.blob(b"ours\n").required("create resolve ours blob");
        let theirs = git.blob(b"theirs\n").required("create resolve theirs blob");
        let path = Path::new("conflict.txt");
        let mut index = git.index().required("read resolve conflict index");
        index
            .remove_path(path)
            .required("remove resolve stage zero entry");
        for (stage, oid) in [(1, base), (2, ours), (3, theirs)] {
            index
                .add(&IndexEntry {
                    ctime: IndexTime::new(0, 0),
                    mtime: IndexTime::new(0, 0),
                    dev: 0,
                    ino: 0,
                    mode: 0o100644,
                    uid: 0,
                    gid: 0,
                    file_size: 0,
                    id: oid,
                    flags: (stage << 12) as u16,
                    flags_extended: 0,
                    path: path.as_os_str().as_encoded_bytes().to_vec(),
                })
                .required("add resolve conflict stage");
        }
        index.write().required("write resolve conflict index");
        fs::write(root.join(path), b"<<<<<<< ours\nconflict\n").required("write resolve markers");

        let output = render_at(root, ["resolve", "conflict.txt", "-u"]);
        let value = assert_success(&output, "resolve");
        assert_eq!(
            value["data"],
            json!([{
                "status": "resolved",
                "path": "conflict.txt",
                "accepted": "current",
            }])
        );
        assert_eq!(
            fs::read(root.join(path)).required("read resolved worktree"),
            b"ours\n"
        );
        let entries = Repository::open(root)
            .required("reopen resolved repository")
            .index()
            .required("read resolved index")
            .iter()
            .filter(|entry| entry.path == b"conflict.txt")
            .collect::<Vec<_>>();
        assert_eq!(entries.len(), 1);
        assert_eq!((entries[0].flags >> 12) & 0x3, 0);
        assert_eq!(entries[0].id, ours);
    }

    #[test]
    fn resolve_index_conflict_selects_incoming_and_base() {
        for (flag, accepted, expected) in [
            ("-i", "incoming", b"theirs\n".as_slice()),
            ("-b", "base", b"base\n".as_slice()),
        ] {
            let repository = TestRepository::new();
            let (base, _ours, theirs) = seed_index_conflict(&repository);
            let selected = if flag == "-i" { theirs } else { base };

            let value = assert_success(
                &render_at(repository.path.as_path(), ["resolve", "conflict.txt", flag]),
                "resolve",
            );
            assert_eq!(
                value["data"],
                json!([{
                    "status": "resolved",
                    "path": "conflict.txt",
                    "accepted": accepted,
                }])
            );
            assert_eq!(
                fs::read(repository.path.join("conflict.txt")).required("read selected side"),
                expected
            );
            let entries = Repository::open(&repository.path)
                .required("reopen selected-side repository")
                .index()
                .required("read selected-side index")
                .iter()
                .filter(|entry| entry.path == b"conflict.txt")
                .collect::<Vec<_>>();
            assert_eq!(entries.len(), 1);
            assert_eq!((entries[0].flags >> 12) & 0x3, 0);
            assert_eq!(entries[0].id, selected);
        }
    }

    #[test]
    fn resolve_refuses_invalid_operand_and_non_conflicted_path() {
        let repository = TestRepository::new();
        assert_invalid(
            &render_at(repository.path.as_path(), ["resolve", "src/main.rs", "-x"]),
            "resolve",
        );
        let error = assert_failed(
            &render_at(repository.path.as_path(), ["resolve", "src/main.rs", "-u"]),
            "resolve",
        );
        assert!(error["error"]
            .as_str()
            .required("resolve missing-conflict error")
            .contains("no unresolved index conflict"));
    }

    #[test]
    fn print_command_returns_native_head_text() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();

        let output = assert_success(&render_at(root, ["print", "src/main.rs"]), "print");

        assert_eq!(
            output["data"],
            serde_json::json!([{
                "path": "src/main.rs",
                "content": "a\nb\nc\n",
            }])
        );
        assert!(!root.join(".sd").exists());
    }

    #[test]
    fn version_exception_renders_text_and_succeeds() {
        assert_eq!(
            render(["-V"]),
            CliOutput {
                stdout: format!("sd v{VERSION}\n"),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            }
        );
    }

    #[test]
    fn missing_command_renders_usage_and_exit_code_two() {
        let output = render(std::iter::empty::<&str>());

        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert!(output
            .stdout
            .starts_with(&format!("sd v{VERSION} (soda)\n\n")));
        assert!(output.stdout.contains("Usage:\n  sd [options] [command]"));
        assert!(output
            .stdout
            .contains("Run 'sd help <command>' for details"));
    }

    #[test]
    fn status_command_returns_a_read_only_native_snapshot() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let expected_head = Repository::open(root)
            .required("open status test repository")
            .head()
            .required("read status test HEAD")
            .target()
            .required("status test HEAD has an object id")
            .to_string();

        let output = render_at(root, ["status"]);
        let value = assert_success(&output, "status");
        let summary = &value["data"]["summary"];

        assert!(crate::interlock::paths_equal(
            Path::new(summary["repoRoot"].as_str().unwrap_or_default()),
            root
        ));
        assert_eq!(summary["initialized"], false);
        assert_eq!(summary["head"], expected_head);
        assert_eq!(summary["clean"], true);
        assert_eq!(value["data"]["files"], serde_json::json!([]));
        assert_eq!(value["data"]["conflicts"], serde_json::json!([]));
        assert!(!root.join(".sd").exists());
    }

    #[test]
    fn diff_command_returns_native_unified_edit_bundle() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("modify diff test file");

        let value = assert_success(&render_at(root, ["diff"]), "diff");
        let records = value["data"].as_array().required("diff data is an array");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0]["kind"], "meta");
        assert_eq!(records[0]["readOnly"], true);

        let file = &records[1];
        assert_eq!(file["kind"], "file");
        assert_eq!(file["path"], "src/main.rs");
        assert_eq!(file["action"], "edit");
        assert_eq!(file["format"], "unified");
        assert_eq!(file["readOnly"], true);
        assert_eq!(file["oldPath"], "src/main.rs");
        assert_eq!(file["newPath"], "src/main.rs");
        assert_eq!(file["additions"], 1);
        assert_eq!(file["deletions"], 1);
        assert!(file["diff"].as_str().required("diff text").contains("@@"));
        assert!(file["diff"].as_str().required("diff text").contains("+B"));
        assert_eq!(file["type"], "text");
        assert_eq!(file["cl"], "default");
        assert_eq!(file["orig"]["kind"], "inline");
        assert_eq!(file["orig"]["encoding"], "utf8");
        assert_eq!(file["orig"]["content"], "a\nb\nc\n");
        assert_eq!(file["changed"]["kind"], "inline");
        assert_eq!(file["changed"]["encoding"], "utf8");
        assert_eq!(file["changed"]["content"], "a\nB\nc\n");
        assert!(file["orig"]["sha256"].as_str().is_some());
        assert!(file["changed"]["sha256"].as_str().is_some());
        assert_eq!(file["oldContent"], "a\nb\nc\n");
        assert_eq!(file["newContent"], "a\nB\nc\n");
    }

    #[test]
    fn files_command_returns_sorted_native_head_paths() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();

        let value = assert_success(&render_at(root, ["files", "..."]), "files");

        assert_eq!(
            value["data"],
            serde_json::json!([{ "path": "src/main.rs" }])
        );
        assert!(!root.join(".sd").exists());
    }

    #[test]
    fn labels_command_returns_sorted_native_tag_names() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = GitRepository::discover(root).required("discover labels test repository");
        git.create_lightweight_tag("z-release", None)
            .required("create z-release");
        git.create_lightweight_tag("a-release", None)
            .required("create a-release");

        let value = assert_success(&render_at(root, ["labels"]), "labels");

        assert_eq!(
            value["data"],
            serde_json::json!([{ "label": "a-release" }, { "label": "z-release" }])
        );
        assert!(!root.join(".sd").exists());
        let filtered = assert_success(&render_at(root, ["labels", "*-release"]), "labels");
        assert_eq!(
            filtered["data"],
            serde_json::json!([{ "label": "a-release" }, { "label": "z-release" }])
        );
    }

    #[test]
    fn label_command_creates_lightweight_and_annotated_tags() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = GitRepository::discover(root).required("discover label test repository");
        git.set_local_config_value("user.name", "Label Author")
            .required("configure label author name");
        git.set_local_config_value("user.email", "label@example.invalid")
            .required("configure label author email");

        let lightweight =
            assert_success(&render_at(root, ["label", "release-lightweight"]), "label");
        assert_eq!(
            lightweight["data"],
            serde_json::json!([{
                "label": "release-lightweight",
                "action": "created",
            }])
        );
        assert_eq!(
            git.resolve_reference("refs/tags/release-lightweight")
                .required("resolve lightweight label")
                .target,
            Some(git.head_commit().required("read label test HEAD"))
        );

        let annotated = assert_success(
            &render_at(root, ["label", "-d", "GA release", "release-annotated"]),
            "label",
        );
        assert_eq!(
            annotated["data"],
            serde_json::json!([{
                "label": "release-annotated",
                "action": "created-annotated",
            }])
        );
        let annotated_target = git
            .resolve_reference("refs/tags/release-annotated")
            .required("resolve annotated label")
            .target
            .required("read annotated label target");
        let annotated_repository =
            Repository::open(root).required("open annotated label repository");
        let tag = annotated_repository
            .find_tag(annotated_target)
            .required("read annotated label object");
        assert_eq!(tag.message(), Ok(Some("GA release")));
    }

    #[test]
    fn label_command_rejects_invalid_usage_duplicate_and_missing_tag_operations() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();

        assert_invalid(&render_at(root, ["label"]), "label");
        assert_invalid(&render_at(root, ["label", "-d"]), "label");
        assert_invalid(&render_at(root, ["label", "delete"]), "label");

        assert_success(&render_at(root, ["label", "stable"]), "label");
        let duplicate = assert_failed(&render_at(root, ["label", "stable"]), "label");
        assert!(duplicate["error"]
            .as_str()
            .required("duplicate label error")
            .contains("already exists"));

        let missing = assert_failed(&render_at(root, ["label", "delete", "missing"]), "label");
        assert!(missing["error"]
            .as_str()
            .required("missing label error")
            .contains("not found"));
    }

    #[test]
    fn describe_command_returns_native_head_commit_summary() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let value = assert_success(&render_at(root, ["describe", "HEAD"]), "describe");
        let sha = GitRepository::discover(root)
            .required("discover describe test repository")
            .head_commit()
            .required("read describe test HEAD")
            .to_string();
        assert_eq!(value["data"][0]["cl"], sha);
        assert_eq!(value["data"][0]["commit"], sha);
        let body = value["data"][0]["body"].as_str().required("describe body");
        assert!(body.contains("workspace command test"));
        assert!(body.contains("src/main.rs"));
        assert!(!root.join(".sd").exists());
        let unknown = assert_failed(&render_at(root, ["describe", "deadbeef"]), "describe");
        assert_eq!(unknown["error"], "soda: unknown changelist deadbeef");
        assert_invalid(&render_at(root, ["describe"]), "describe");
    }

    #[test]
    fn annotate_command_returns_native_head_line_attribution() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();

        let value = assert_success(&render_at(root, ["annotate", "src/main.rs"]), "annotate");
        let records = value["data"]
            .as_array()
            .required("annotate data is an array");

        assert_eq!(records.len(), 3);
        assert_eq!(records[0]["line"], 1);
        assert_eq!(records[0]["author"], "Soda Test");
        assert_eq!(records[0]["email"], "soda-test@example.invalid");
        assert!(records[0]["sha"].as_str().is_some());
        assert!(records[0]["date"]
            .as_str()
            .is_some_and(|date| !date.is_empty()));
        assert_eq!(records[0]["summary"], "workspace command test");
    }

    #[test]
    fn classification_keeps_unsupported_command_input() {
        assert_eq!(
            classify(["status", "--json"]),
            Classification::UnsupportedCommand("status".to_owned())
        );
    }

    #[test]
    fn progress_command_ignores_leading_global_perf_flags() {
        let args = |flag: &str| vec![flag.to_owned(), "sync".to_owned()];

        assert_eq!(progress_command(&args("-z")), "sync");
        assert_eq!(progress_command(&args("-Z")), "sync");
    }

    #[test]
    fn public_dispatch_inventory_matches_schema_catalog() {
        let schema = crate::schema::top_level_command_names()
            .required("read schema command inventory")
            .into_iter()
            .collect::<BTreeSet<_>>();
        let dispatch = WORKSPACE_COMMANDS
            .iter()
            .chain(SPECIAL_PUBLIC_COMMANDS)
            .map(|command| (*command).to_owned())
            .collect::<BTreeSet<_>>();

        assert_eq!(dispatch, schema);
        assert!(is_public_dispatch_command("abort"));
        assert!(is_public_dispatch_command("continue"));
    }

    #[test]
    fn json_escaping_protects_unsupported_command_text() {
        let output = render(["bad\"command\\line\n"]);

        assert_eq!(output.exit_code, INVALID_INPUT_EXIT_CODE);
        assert!(output
            .stdout
            .contains("\"command\":\"bad\\\"command\\\\line\\n\""));
        assert!(output
            .stdout
            .contains("\"error\":\"soda: unknown command 'bad\\\"command\\\\line\\n'\""));
    }

    #[test]
    fn assign_accepts_multiple_files_and_description() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
        fs::write(root.join("src/extra.rs"), b"new extra\n").required("add extra");

        let output = assert_success(
            &render_at(
                root,
                [
                    "assign",
                    "src/main.rs",
                    "-c",
                    "feature",
                    "src/extra.rs",
                    "-d",
                    "Grouped changes",
                    "src/main.rs",
                ],
            ),
            "assign",
        );
        assert_eq!(
            output["data"]
                .as_array()
                .required("assignment records")
                .len(),
            2
        );
        let state = crate::workspace_init::cli_workspace(root, "verify")
            .required("read assigned workspace")
            .store
            .read("verify")
            .required("read assigned pending state");
        let assigned = &state.changelists["feature"];
        assert_eq!(assigned.description, "Grouped changes");
        assert_eq!(
            assigned
                .files
                .iter()
                .map(|file| file.workspace_path.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["src/main.rs", "src/extra.rs"])
        );
        assert!(assigned.files.iter().all(|file| file.auto == Some(false)));
    }

    #[test]
    fn assign_aliases_reports_transfer_from_legacy_owner() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
        assert_success(
            &render_at(root, ["assign", "-c", "feature", "src/main.rs"]),
            "assign",
        );
        let context = crate::workspace_init::cli_workspace(root, "seed").required("open workspace");
        let mut state = context.store.read("seed").required("read pending");
        crate::workspace_ops::create_changelist(&mut state, "legacy", "", "seed")
            .required("create legacy owner");
        let mut alias = state.changelists["feature"].files[0].clone();
        alias.workspace_path = r"src\main.rs".to_owned();
        state.changelists["legacy"].files.push(alias);
        crate::sidecar::write_pending(&context.store.pending_path(), &state)
            .required("seed legacy alias");

        let output = assert_success(
            &render_at(
                root,
                ["assign", "-c", "feature", "-d", "Merged", "src/main.rs"],
            ),
            "assign",
        );
        assert_eq!(
            output["data"],
            json!([{"path": "src/main.rs", "action": "assigned", "cl": "feature", "from": "legacy"}]),
        );
    }

    #[test]
    fn assign_keeps_description_when_files_already_targeted() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src/main.rs"), b"changed main\n").required("change main");
        assert_success(
            &render_at(
                root,
                ["assign", "-c", "feature", "-d", "Keep this", "src/main.rs"],
            ),
            "assign",
        );
        let output = assert_success(
            &render_at(
                root,
                [
                    "assign",
                    "-c",
                    "feature",
                    "src/main.rs",
                    "-d",
                    "Ignore this",
                ],
            ),
            "assign",
        );
        assert_eq!(output["data"][0]["action"], "already");
        let state = crate::workspace_init::cli_workspace(root, "verify")
            .required("read assigned workspace")
            .store
            .read("verify")
            .required("read assigned pending state");
        assert_eq!(state.changelists["feature"].description, "Keep this");
    }

    #[test]
    fn workspace_command_persists_and_reads_native_sidecar_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");

        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open test file");
        fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("change test file");

        assert_success(
            &render_at(root, ["assign", "-c", "feature", "src/main.rs"]),
            "assign",
        );
        assert_success(&render_at(root, ["change", "other"]), "change");
        assert_success(
            &render_at(root, ["assign", "-c", "other", "src/main.rs"]),
            "assign",
        );
        let chunk = assert_success(
            &render_at(root, ["chunk", "-c", "feature", "src/main.rs:2-2"]),
            "chunk",
        );
        assert_eq!(chunk["data"][0]["chunkCount"], 1);

        let chunks = assert_success(&render_at(root, ["chunks"]), "chunks");
        assert_eq!(chunks["data"][0]["path"], "src/main.rs");
        assert_eq!(chunks["data"][0]["cl"], "feature");

        let opened = assert_success(&render_at(root, ["opened", "-c", "feature"]), "opened");
        assert_eq!(opened["data"]["changelists"][0]["cl"], "feature");
        assert_eq!(
            opened["data"]["changelists"][0]["files"][0]["path"],
            "src/main.rs"
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen persisted workspace")
            .store
            .read("verify")
            .required("read persisted pending state");
        assert_eq!(persisted.changelists["other"].files.len(), 1);
        assert_eq!(
            persisted
                .chunk_ownership
                .as_ref()
                .required("read persisted chunk ownership")["//depot/src/main.rs"][0]
                .cl,
            "feature"
        );
    }

    #[test]
    fn revert_scoped_chunked_edit_preserves_sibling_changelist_chunks() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert_success(&render_at(root, ["change", "other"]), "change");

        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        let head = GitRepository::discover(root)
            .required("discover chunked revert repository")
            .head_commit()
            .required("read chunked revert HEAD")
            .to_string();
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head.clone(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open chunked revert file");
        let mut state = context
            .store
            .read("read chunked revert state")
            .required("read chunked revert pending state");
        state.changelists.insert(
            "other".to_owned(),
            PendingChangelist {
                description: "Sibling work".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: head,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "seed".to_owned(),
                updated_at: "seed".to_owned(),
                blocks: None,
            },
        );
        state.chunk_ownership = Some(
            [(
                "//depot/src/main.rs".to_owned(),
                vec![
                    ChunkAssignment {
                        head_start: 0,
                        head_lines: 1,
                        cl: "feature".to_owned(),
                        sig: None,
                    },
                    ChunkAssignment {
                        head_start: 2,
                        head_lines: 1,
                        cl: "other".to_owned(),
                        sig: None,
                    },
                ],
            )]
            .into_iter()
            .collect(),
        );
        sidecar::write_pending(&context.store.pending_path(), &state)
            .required("write chunked revert fixture");
        fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write chunked edit");
        let prepared = crate::workspace_init::cli_workspace(root, "prepared")
            .required("reopen prepared chunked revert workspace")
            .store
            .read("read prepared chunked revert state")
            .required("read prepared chunked revert state");
        assert_eq!(
            prepared
                .chunk_ownership
                .as_ref()
                .required("prepared chunk ownership")["//depot/src/main.rs"]
                .len(),
            2
        );

        let reverted = assert_success(
            &render_at(root, ["revert", "-c", "feature", "src/main.rs"]),
            "revert",
        );
        assert_eq!(reverted["data"][0]["path"], "src/main.rs");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read chunked reverted file"),
            b"a\nb\nC\n"
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen chunked revert workspace")
            .store
            .read("read chunked revert result")
            .required("read chunked revert result");
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(persisted.changelists["other"]
            .files
            .iter()
            .any(|file| { file.workspace_path == "src/main.rs" }));
        assert_eq!(
            persisted
                .chunk_ownership
                .as_ref()
                .required("read sibling chunk ownership")["//depot/src/main.rs"][0]
                .cl,
            "other"
        );
    }

    #[test]
    fn change_delete_removes_named_changelist_and_chunk_ownership() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");

        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        let mut state = context
            .store
            .read("read before delete")
            .required("read pending state");
        state.chunk_ownership = Some(
            [(
                "//depot/src/main.rs".to_owned(),
                vec![ChunkAssignment {
                    head_start: 1,
                    head_lines: 1,
                    cl: "feature".to_owned(),
                    sig: None,
                }],
            )]
            .into_iter()
            .collect(),
        );
        sidecar::write_pending(&context.store.pending_path(), &state)
            .required("write chunk ownership fixture");

        let deleted = assert_success(&render_at(root, ["change", "delete", "feature"]), "change");
        assert_eq!(
            deleted["data"],
            json!([{
                "cl": "feature",
                "action": "deleted",
            }])
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen deleted workspace")
            .store
            .read("verify")
            .required("read deleted pending state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert_eq!(persisted.chunk_ownership, None);
    }

    #[test]
    fn change_delete_refuses_default_and_unknown_changelists() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let default_result = render_at(root, ["change", "delete", DEFAULT_CHANGELIST]);
        assert_failed(&default_result, "change");
        assert_eq!(
            json_output(&default_result)["error"],
            "soda: Default change can't be deleted."
        );

        let unknown_result = render_at(root, ["change", "delete", "missing"]);
        assert_failed(&unknown_result, "change");
        assert_eq!(
            json_output(&unknown_result)["error"],
            "soda: changelist 'missing' does not exist"
        );
    }

    #[test]
    fn change_delete_refuses_opened_files_without_mutating_pending_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open file in feature changelist");
        let before =
            fs::read(context.store.pending_path()).required("read pending state before refusal");

        let result = render_at(root, ["change", "delete", "feature"]);
        assert_failed(&result, "change");
        assert_eq!(
            json_output(&result)["error"],
            "soda: Change feature has 1 opened file(s) associated with it and can't be deleted."
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending state after refusal"),
            before
        );
    }

    #[test]
    fn reword_updates_pending_changelist_description() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        let before = crate::workspace_init::cli_workspace(root, "before")
            .required("open workspace before reword")
            .store
            .read("before")
            .required("read pending state before reword")
            .changelists["feature"]
            .updated_at
            .clone();

        let result = assert_success(
            &render_at(
                root,
                ["reword", "-c", "feature", "-d", "Updated description"],
            ),
            "reword",
        );
        assert_eq!(
            result["data"],
            json!([{
                "cl": "feature",
                "description": "Updated description",
            }])
        );

        let persisted = crate::workspace_init::cli_workspace(root, "after")
            .required("reopen workspace after reword")
            .store
            .read("after")
            .required("read pending state after reword");
        assert_eq!(
            persisted.changelists["feature"].description,
            "Updated description"
        );
        assert_ne!(persisted.changelists["feature"].updated_at, before);
    }

    #[test]
    fn reword_rejects_invalid_shape_and_unknown_pending_changelist() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let invalid = render_at(root, ["reword", "-c", "feature"]);
        assert_invalid(&invalid, "reword");

        let unknown = render_at(
            root,
            ["reword", "-c", "missing", "-d", "Updated description"],
        );
        assert_failed(&unknown, "reword");
        assert_eq!(
            json_output(&unknown)["error"],
            "soda: Change missing unknown."
        );
    }

    #[test]
    fn reference_transaction_phases_run_in_order_and_clear_pending_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submit test repository");
        let mut config = git.config().required("open submit test config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure submit author email");
        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).required("create submit guard hooks directory");
        let trace_path = root.join("hook-trace.txt");
        let trace = trace_path.to_string_lossy().replace('\\', "/");
        for (name, body) in [
            (
                "pre-commit",
                format!("#!/bin/sh\nprintf 'pre-commit\\n' >> \"{trace}\"\n"),
            ),
            (
                "reference-transaction",
                format!("#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\n"),
            ),
        ] {
            let hook = hooks_dir.join(name);
            fs::write(&hook, body).required("write submit guard hook");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(&hook)
                    .required("read submit guard hook metadata")
                    .permissions();
                permissions.set_mode(0o755);
                fs::set_permissions(&hook, permissions)
                    .required("make submit guard hook executable");
            }
        }
        let before = git
            .head()
            .required("read submit test HEAD")
            .target()
            .required("submit test HEAD has an object id");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        let added_path = root.join("src/added.txt");
        fs::write(&added_path, b"submitted content\n").required("write submit file");
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/added.txt".to_owned(),
                    depot_path: "//depot/src/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open submit file");

        let result = assert_success(
            &render_at(
                root,
                ["submit", "-c", "feature", "-d", "Add submitted file"],
            ),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("submit output contains commit id");
        let commit_id = git2::Oid::from_str(commit_id).required("parse submitted commit id");
        assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/added.txt"]);
        assert_eq!(
            fs::read_to_string(&trace_path).required("read submit guard trace"),
            "pre-commit\nreference-transaction:prepared\nreference-transaction:committed\n"
        );
        let journal_records =
            crate::journal::read_records(context.store.journal_dir(), isize::MAX).records;
        let submit_event_id = journal_records
            .iter()
            .find_map(|record| match record {
                JournalRecord::Begin {
                    command, event_id, ..
                } if command == "submit" => Some(event_id.clone()),
                _ => None,
            })
            .required("submit begin event");
        let submit_end = journal_records
            .iter()
            .find_map(|record| match record {
                JournalRecord::End {
                    event_id,
                    lifecycle_hooks,
                    ..
                } if event_id == &submit_event_id => Some(lifecycle_hooks),
                _ => None,
            })
            .and_then(|hooks| hooks.as_ref())
            .required("submit hook journal");
        assert_eq!(
            submit_end
                .iter()
                .map(|hook| hook.hook.as_str())
                .collect::<Vec<_>>(),
            vec![
                "pre-commit",
                "reference-transaction",
                "reference-transaction"
            ]
        );
        assert_eq!(
            submit_end
                .iter()
                .map(|hook| hook.phase.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("guard"), Some("guard"), Some("guard")]
        );
        assert_eq!(
            submit_end
                .iter()
                .map(|hook| hook.completion.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("success"), Some("success"), Some("success")]
        );

        let head = git
            .head()
            .required("read submit test updated HEAD")
            .target()
            .required("updated submit test HEAD has an object id");
        assert_eq!(head, commit_id);
        assert_ne!(head, before);

        let commit = git.find_commit(commit_id).required("find submitted commit");
        assert_eq!(
            commit.parent_id(0).required("read submitted parent"),
            before
        );
        assert_eq!(
            commit.message().required("read submitted message"),
            "Add submitted file"
        );
        assert_eq!(
            commit
                .author()
                .name()
                .required("read submitted author name"),
            "Submit Author"
        );
        assert_eq!(
            commit
                .author()
                .email()
                .required("read submitted author email"),
            "submit-author@example.invalid"
        );
        assert_eq!(
            commit
                .committer()
                .name()
                .required("read submitted committer name"),
            "Submit Author"
        );
        assert_eq!(
            commit
                .committer()
                .email()
                .required("read submitted committer email"),
            "submit-author@example.invalid"
        );
        let blob = commit
            .tree()
            .required("read submitted tree")
            .get_path(Path::new("src/added.txt"))
            .required("find submitted file")
            .to_object(&git)
            .required("read submitted blob")
            .peel_to_blob()
            .required("read submitted blob contents");
        assert_eq!(blob.content(), b"submitted content\n");

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen submitted workspace")
            .store
            .read("verify")
            .required("read submitted pending state");
        assert!(persisted.changelists["default"].files.is_empty());
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(added_path.exists());
    }

    #[test]
    fn reference_transaction_prepared_failure_runs_aborted_without_moving_head() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open prepared failure repository");
        let mut config = git.config().required("open prepared failure test config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure prepared failure author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure prepared failure author email");
        let before = git
            .head()
            .required("read prepared failure HEAD")
            .target()
            .required("prepared failure HEAD has an object id");
        let trace_path = root.join("hook-trace.txt");
        let trace = trace_path.to_string_lossy().replace('\\', "/");
        write_submit_guard_hook(
            root,
            "reference-transaction",
            format!(
                "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"prepared\" ]; then printf 'prepared guard output\\n' >&2; exit 9; fi\n"
            ),
        );
        let added_path = seed_added_submit_file(root, "feature", "src/prepared.txt", "prepared");

        let failure = assert_failed(
            &render_at(root, ["submit", "-c", "feature", "-d", "Prepared failure"]),
            "submit",
        );
        let error = failure["error"].as_str().required("prepared failure error");
        assert!(error.contains("prepared"));
        assert!(error.contains("prepared guard output"));
        assert_eq!(
            fs::read_to_string(&trace_path).required("read prepared failure trace"),
            "reference-transaction:prepared\nreference-transaction:aborted\n"
        );
        assert_eq!(
            Repository::open(root)
                .required("reopen prepared failure repository")
                .head()
                .required("read prepared failure result HEAD")
                .target(),
            Some(before)
        );
        assert!(added_path.is_file());
        let state = crate::workspace_init::cli_workspace(root, "prepared-verify")
            .required("open prepared failure workspace")
            .store
            .read("prepared-verify")
            .required("read prepared failure pending state");
        assert!(state
            .changelists
            .get("feature")
            .is_some_and(|changelist| !changelist.files.is_empty()));
    }

    #[test]
    fn reference_transaction_cas_failure_runs_aborted_without_submitting() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open CAS failure repository");
        let mut config = git.config().required("open CAS failure test config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure CAS failure author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure CAS failure author email");
        let before = git
            .head()
            .required("read CAS failure HEAD")
            .target()
            .required("CAS failure HEAD has an object id");
        let parent = git
            .find_commit(before)
            .required("read CAS failure parent commit");
        let signature = Signature::now("CAS Author", "cas@example.invalid")
            .required("create CAS failure signature");
        let alternate = git
            .commit(
                Some("refs/heads/cas-alternate"),
                &signature,
                &signature,
                "CAS race",
                &parent.tree().required("read CAS failure parent tree"),
                &[&parent],
            )
            .required("create CAS failure alternate commit");
        let head_ref = git
            .head()
            .required("read CAS failure branch")
            .name()
            .required("CAS failure branch has a name")
            .to_owned();
        let trace_path = root.join("hook-trace.txt");
        let trace = trace_path.to_string_lossy().replace('\\', "/");
        write_submit_guard_hook(
            root,
            "reference-transaction",
            format!(
                "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"prepared\" ]; then git -c core.hooksPath=__no_hooks__ update-ref \"{head_ref}\" \"{alternate}\"; fi\n"
            ),
        );
        let added_path = seed_added_submit_file(root, "feature", "src/cas.txt", "cas");

        let failure = assert_failed(
            &render_at(root, ["submit", "-c", "feature", "-d", "CAS failure"]),
            "submit",
        );
        assert!(!failure["error"]
            .as_str()
            .required("CAS failure error")
            .trim()
            .is_empty());
        assert_eq!(
            fs::read_to_string(&trace_path).required("read CAS failure trace"),
            "reference-transaction:prepared\nreference-transaction:aborted\n"
        );
        assert_eq!(
            Repository::open(root)
                .required("reopen CAS failure repository")
                .head()
                .required("read CAS failure result HEAD")
                .target(),
            Some(alternate)
        );
        assert!(added_path.is_file());
        let state = crate::workspace_init::cli_workspace(root, "cas-verify")
            .required("open CAS failure workspace")
            .store
            .read("cas-verify")
            .required("read CAS failure pending state");
        assert!(state
            .changelists
            .get("feature")
            .is_some_and(|changelist| !changelist.files.is_empty()));
    }

    #[test]
    fn reference_transaction_committed_failure_reports_post_mutation_and_cleans_pending_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open committed failure repository");
        let mut config = git.config().required("open committed failure test config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure committed failure author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure committed failure author email");
        let before = git
            .head()
            .required("read committed failure HEAD")
            .target()
            .required("committed failure HEAD has an object id");
        let trace_path = root.join("hook-trace.txt");
        let trace = trace_path.to_string_lossy().replace('\\', "/");
        write_submit_guard_hook(
            root,
            "reference-transaction",
            format!(
                "#!/bin/sh\nprintf 'reference-transaction:%s\\n' \"$1\" >> \"{trace}\"\nif [ \"$1\" = \"committed\" ]; then printf 'committed guard output\\n' >&2; exit 13; fi\n"
            ),
        );
        let added_path = seed_added_submit_file(root, "feature", "src/committed.txt", "committed");

        let failure = assert_failed(
            &render_at(root, ["submit", "-c", "feature", "-d", "Committed failure"]),
            "submit",
        );
        let error = failure["error"]
            .as_str()
            .required("committed failure error");
        assert!(error.contains("submitted"));
        assert!(error.contains("committed"));
        assert!(error.contains("committed guard output"));
        assert_eq!(
            fs::read_to_string(&trace_path).required("read committed failure trace"),
            "reference-transaction:prepared\nreference-transaction:committed\n"
        );
        let after = Repository::open(root)
            .required("reopen committed failure repository")
            .head()
            .required("read committed failure result HEAD")
            .target()
            .required("committed failure result HEAD has an object id");
        assert_ne!(after, before);
        assert!(added_path.exists());
        let context = crate::workspace_init::cli_workspace(root, "committed-verify")
            .required("open committed failure workspace");
        let state = context
            .store
            .read("committed-verify")
            .required("read committed failure pending state");
        assert!(state.changelists["default"].files.is_empty());
        assert!(!state.changelists.contains_key("feature"));
        let history = read_history(context.store.undo_history_path())
            .required("read committed failure undo history");
        assert_eq!(history.undo.len(), 1);
        assert_eq!(history.undo[0].command, "submit");
    }

    #[test]
    fn lifecycle_boundaries_dispatch_expected_hooks_once_and_honor_no_hooks() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let trace_path = root.join("lifecycle-trace.txt");
        let trace = trace_path.to_string_lossy().replace('\\', "/");
        write_submit_guard_hook(
            root,
            "post-merge",
            format!("#!/bin/sh\nprintf 'post-merge:%s:%s\\n' \"$#\" \"$1\" >> \"{trace}\"\n"),
        );
        write_submit_guard_hook(
            root,
            "post-checkout",
            format!(
                "#!/bin/sh\nprintf 'post-checkout:%s:%s:%s:%s\\n' \"$#\" \"$1\" \"$2\" \"$3\" >> \"{trace}\"\n"
            ),
        );

        let before = read_repository_head(root).required("read lifecycle boundary base head");
        let after = repository
            .commit_current_index("lifecycle boundary move")
            .to_string();
        let dispatch = LifecycleDispatch {
            dispatch_args: Vec::new(),
            no_hooks: false,
            preview: false,
            before_head: Some(before.clone()),
        };
        let mut hook_journal = Vec::new();

        let (pull_data, pull_hook) = attach_lifecycle_hook(
            "pull",
            &json!([{"status": "fast-forward"}]),
            Some(&dispatch),
            Some(&after),
            root,
            &mut hook_journal,
        )
        .required("dispatch pull lifecycle hook");
        assert_eq!(
            pull_hook
                .as_ref()
                .required("pull lifecycle hook result")
                .hook,
            "post-merge"
        );
        assert_eq!(pull_data["hooks"][0]["hook"], "post-merge");

        let (sync_data, sync_hook) = attach_lifecycle_hook(
            "sync",
            &json!([{"pullStatus": "merged"}]),
            Some(&dispatch),
            Some(&after),
            root,
            &mut hook_journal,
        )
        .required("dispatch sync lifecycle hook");
        assert_eq!(
            sync_hook
                .as_ref()
                .required("sync lifecycle hook result")
                .hook,
            "post-merge"
        );
        assert_eq!(sync_data["hooks"][0]["hook"], "post-merge");

        let (stream_data, stream_hook) = attach_lifecycle_hook(
            "stream",
            &json!({"status": "switched"}),
            Some(&dispatch),
            Some(&after),
            root,
            &mut hook_journal,
        )
        .required("dispatch stream lifecycle hook");
        assert_eq!(
            stream_hook
                .as_ref()
                .required("stream lifecycle hook result")
                .hook,
            "post-checkout"
        );
        assert_eq!(stream_data["hooks"][0]["hook"], "post-checkout");
        assert_eq!(
            fs::read_to_string(&trace_path).required("read lifecycle hook trace"),
            format!("post-merge:1:0\npost-merge:1:0\npost-checkout:3:{before}:{after}:1\n")
        );
        assert_eq!(hook_journal.len(), 3);

        let no_hooks = LifecycleDispatch {
            no_hooks: true,
            ..dispatch
        };
        let (skipped_data, skipped_hook) = attach_lifecycle_hook(
            "stream",
            &json!({"status": "switched"}),
            Some(&no_hooks),
            Some(&after),
            root,
            &mut hook_journal,
        )
        .required("dispatch skipped lifecycle hook");
        assert_eq!(skipped_data["hooks"][0]["skipped"], "flag");
        assert_eq!(
            skipped_hook
                .as_ref()
                .required("skipped lifecycle hook result")
                .skipped
                .as_deref(),
            Some("flag")
        );
        assert_eq!(hook_journal.len(), 4);
        assert_eq!(
            fs::read_to_string(&trace_path).required("read skipped lifecycle trace"),
            format!("post-merge:1:0\npost-merge:1:0\npost-checkout:3:{before}:{after}:1\n")
        );
    }

    #[test]
    fn lifecycle_hook_failure_is_journaled_and_next_invocation_recovers() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["init"]), "init");
        write_submit_guard_hook(
            root,
            "post-checkout",
            "#!/bin/sh\nprintf 'lifecycle failed\\n'\nexit 7\n".to_owned(),
        );

        let first_before = read_repository_head(root).required("read first recovery head");
        let first_after = repository
            .commit_current_index("first lifecycle recovery move")
            .to_string();
        let first_dispatch = LifecycleDispatch {
            dispatch_args: Vec::new(),
            no_hooks: false,
            preview: false,
            before_head: Some(first_before.clone()),
        };
        let first_args = vec!["stream".to_owned()];
        let first_capture =
            RuntimeJournalCapture::start(root, &first_args, Instant::now(), &mut Vec::new())
                .required("start first lifecycle journal");
        let mut first_journal = Vec::new();
        let (_, failed_hook) = attach_lifecycle_hook(
            "stream",
            &json!({"status": "switched"}),
            Some(&first_dispatch),
            Some(&first_after),
            root,
            &mut first_journal,
        )
        .required("attach failed lifecycle hook");
        let failed_hook = failed_hook.required("failed lifecycle hook result");
        assert_eq!(
            failed_hook.outcome,
            crate::hook_protocol::HookOutcome::Failed
        );
        assert_eq!(failed_hook.exit_code, 7);
        assert_eq!(first_journal[0].completion.as_deref(), Some("failed"));
        first_capture.finish(
            &CliOutput {
                stdout: "{}".to_owned(),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            },
            &first_journal,
        );

        write_submit_guard_hook(
            root,
            "post-checkout",
            "#!/bin/sh\nprintf 'lifecycle recovered\\n'\nexit 0\n".to_owned(),
        );
        let second_after = repository
            .commit_current_index("second lifecycle recovery move")
            .to_string();
        let second_dispatch = LifecycleDispatch {
            before_head: Some(first_after),
            ..first_dispatch
        };
        let second_args = vec!["stream".to_owned()];
        let second_capture =
            RuntimeJournalCapture::start(root, &second_args, Instant::now(), &mut Vec::new())
                .required("start second lifecycle journal");
        let mut second_journal = Vec::new();
        let (_, recovered_hook) = attach_lifecycle_hook(
            "stream",
            &json!({"status": "switched"}),
            Some(&second_dispatch),
            Some(&second_after),
            root,
            &mut second_journal,
        )
        .required("attach recovered lifecycle hook");
        let recovered_hook = recovered_hook.required("recovered lifecycle hook result");
        assert_eq!(
            recovered_hook.outcome,
            crate::hook_protocol::HookOutcome::Success
        );
        assert_eq!(second_journal[0].completion.as_deref(), Some("success"));
        second_capture.finish(
            &CliOutput {
                stdout: "{}".to_owned(),
                stderr: String::new(),
                exit_code: SUCCESS_EXIT_CODE,
            },
            &second_journal,
        );

        let context = crate::workspace_init::cli_workspace(root, "read recovery journal")
            .required("reopen recovery journal workspace");
        let records = crate::journal::read_records(context.store.journal_dir(), isize::MAX).records;
        let ends = records
            .iter()
            .filter_map(|record| match record {
                JournalRecord::End {
                    status,
                    lifecycle_hooks,
                    ..
                } => Some((status, lifecycle_hooks)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ends.len(), 2);
        assert!(matches!(ends[0].0, JournalStatus::Ok));
        assert!(matches!(ends[1].0, JournalStatus::Ok));
        assert_eq!(
            ends[0]
                .1
                .as_ref()
                .required("recovered lifecycle journal hooks")[0]
                .completion
                .as_deref(),
            Some("success")
        );
        assert_eq!(
            ends[1]
                .1
                .as_ref()
                .required("failed lifecycle journal hooks")[0]
                .completion
                .as_deref(),
            Some("failed")
        );
    }

    #[test]
    fn commit_block_refuses_submit_before_hooks_and_preserves_pending_work() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let added = seed_added_submit_file(root, "feature", "src/policy.txt", "policy-seed");
        assert_success(
            &render_at(root, ["config", "set", "commit.blocked", "true"]),
            "config",
        );
        write_submit_guard_hook(
            root,
            "pre-commit",
            "#!/bin/sh\nprintf 'hook must not run\\n' >&2\nexit 9\n".to_owned(),
        );
        let context = cli_workspace(root, "policy-before").required("open policy workspace");
        let pending_path = context.store.pending_path();
        let pending = fs::read(&pending_path).required("read pending before refusal");
        let git = Repository::open(root).required("open policy repository");
        let head = git.head().required("read original HEAD").target();
        let index = fs::read(git.path().join("index")).required("read original index");

        let failure = render_at(root, ["submit", "-c", "feature", "-d", "Blocked submit"]);
        assert!(json_output(&failure)["error"]
            .as_str()
            .is_some_and(|error| error.contains("commit.blocked=true")));
        assert_eq!(failure.exit_code, COMMAND_ERROR_EXIT_CODE);
        assert_eq!(git.head().required("read refused HEAD").target(), head);
        assert_eq!(
            fs::read(git.path().join("index")).required("read refused index"),
            index
        );
        assert_eq!(
            fs::read(pending_path).required("read refused pending"),
            pending
        );
        assert_eq!(
            fs::read(added).required("read preserved file"),
            b"submitted content\n"
        );
    }

    #[test]
    fn commit_block_enabled_by_a_hook_refuses_the_writer_and_recovers(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let added = seed_added_submit_file(root, "feature", "src/late-policy.txt", "late-policy");
        let git = Repository::open(root)?;
        let mut config = git.config()?;
        config.set_str("user.name", "Marcus Markiewicz")?;
        config.set_str("user.email", "supermem613@example.invalid")?;
        assert_success(
            &render_at(root, ["config", "set", "commit.blocked", "false"]),
            "config",
        );
        let context = cli_workspace(root, "late-policy-before")?;
        let pending = fs::read(context.store.pending_path())?;
        let head = git.head()?.target();
        let index = fs::read(git.path().join("index"))?;
        write_submit_guard_hook(
            root, "pre-commit",
            "#!/bin/sh\nprintf '%s\\n' '{\"version\":1,\"commit\":{\"blocked\":\"true\"}}' > .sd/config.json\n".to_owned(),
        );
        let refusal = render_at(root, ["submit", "-c", "feature", "-d", "Late policy"]);
        assert!(
            refusal.stdout.contains("commit.blocked=true"),
            "{}",
            refusal.stdout
        );
        assert_eq!(refusal.exit_code, COMMAND_ERROR_EXIT_CODE);
        assert_eq!(git.head()?.target(), head);
        assert_eq!(fs::read(git.path().join("index"))?, index);
        assert_eq!(fs::read(context.store.pending_path())?, pending);
        assert_eq!(fs::read(added)?, b"submitted content\n");
        write_submit_guard_hook(root, "pre-commit", "#!/bin/sh\nexit 0\n".to_owned());
        assert_success(
            &render_at(root, ["config", "set", "commit.blocked", "false"]),
            "config",
        );
        let submitted = assert_success(
            &render_at(root, ["submit", "-c", "feature", "-d", "Recovered submit"]),
            "submit",
        );
        let commit = Oid::from_str(
            submitted["data"][0]["commit"]
                .as_str()
                .required("recovered commit"),
        )?;
        assert_eq!(git.head()?.target(), Some(commit));
        assert_eq!(git.find_commit(commit)?.message()?, "Recovered submit");
        Ok(())
    }

    #[test]
    fn commit_block_allows_pending_changelists_and_description_reword() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        crate::workspace_init::initialize(root, "pending-policy")
            .required("initialize pending policy workspace");
        assert_success(
            &render_at(root, ["config", "set", "commit.blocked", "true"]),
            "config",
        );
        assert_success(&render_at(root, ["change", "policy-list"]), "change");
        let result = assert_success(
            &render_at(
                root,
                ["reword", "-c", "policy-list", "-d", "Pending description"],
            ),
            "reword",
        );
        assert_eq!(result["data"][0]["description"], "Pending description");
        let context =
            cli_workspace(root, "pending-policy").required("open pending policy workspace");
        let state = context
            .store
            .read("pending-policy")
            .required("read pending policy state");
        assert_eq!(
            state.changelists["policy-list"].description,
            "Pending description"
        );
    }

    #[test]
    fn submit_runs_pre_commit_guard_before_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open pre-commit guard test repository");
        let mut config = git.config().required("open pre-commit guard test config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure pre-commit guard author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure pre-commit guard author email");
        let before = git
            .head()
            .required("read pre-commit guard test HEAD")
            .target()
            .required("pre-commit guard test HEAD has an object id");

        let hooks_dir = root.join(".git").join("hooks");
        fs::create_dir_all(&hooks_dir).required("create pre-commit guard hooks directory");
        let hook = hooks_dir.join("pre-commit");
        fs::write(
            &hook,
            "#!/bin/sh\nprintf 'blocked by pre-commit\\n' >&2\nexit 9\n",
        )
        .required("write pre-commit guard hook");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(&hook)
                .required("read pre-commit guard hook metadata")
                .permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&hook, permissions)
                .required("make pre-commit guard hook executable");
        }

        assert_success(&render_at(root, ["change", "feature"]), "change");
        let added_path = root.join("src/guarded.txt");
        fs::write(&added_path, b"guarded content\n").required("write guarded submit file");
        let context = crate::workspace_init::cli_workspace(root, "guard-seed")
            .required("open pre-commit guard workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/guarded.txt".to_owned(),
                    depot_path: "//depot/src/guarded.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "guard-seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "guard-seed",
            )
            .required("open guarded submit file");

        let failure = render_at(
            root,
            ["submit", "-c", "feature", "-d", "Blocked guarded submit"],
        );
        assert_eq!(failure.exit_code, COMMAND_ERROR_EXIT_CODE);
        assert!(json_output(&failure)["error"]
            .as_str()
            .is_some_and(|error| error.contains("pre-commit")));
        assert_eq!(
            git.head()
                .required("read HEAD after blocked submit")
                .target(),
            Some(before)
        );
        assert!(added_path.is_file());
        let state = crate::workspace_init::cli_workspace(root, "guard-after")
            .required("reopen pre-commit guard workspace")
            .store
            .read("guard-after")
            .required("read pending state after blocked submit");
        assert!(state
            .changelists
            .get("feature")
            .is_some_and(|changelist| !changelist.files.is_empty()));
    }

    #[test]
    fn submit_records_undo_history() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submit undo repository");
        let mut config = git.config().required("open submit undo config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure submit undo author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure submit undo author email");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        let added_path = root.join("src/added.txt");
        fs::write(&added_path, b"submitted content\n").required("write submit undo file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open submit undo workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/added.txt".to_owned(),
                    depot_path: "//depot/src/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open submit undo file");

        assert_success(
            &render_at(
                root,
                ["submit", "-c", "feature", "-d", "Add submitted file"],
            ),
            "submit",
        );
        let history_path = context.store.undo_history_path();
        let history = read_history(&history_path).required("read submit undo history");
        assert_eq!(history.undo.len(), 1);
        let operation = history.undo.last().required("submit undo history entry");
        assert_eq!(operation.command, "submit");
        assert_ne!(operation.before.file, operation.after.file);
        assert_ne!(operation.before.state_hash, operation.after.state_hash);

        let event_id = operation.event_id.clone();
        assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
        assert_eq!(
            fs::read(&added_path).required("read restored submitted file"),
            b"submitted content\n"
        );
        let restored = context
            .store
            .read("verify submit undo pending")
            .required("read restored submit pending state");
        let opened = restored
            .changelists
            .get("feature")
            .required("restored submit changelist")
            .files
            .first()
            .required("restored submit opened file");
        assert_eq!(opened.workspace_path, "src/added.txt");
        assert_eq!(opened.action, "add");
    }

    #[test]
    fn submit_commits_whole_file_edits_and_clears_pending_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open edit submit repository");
        let mut config = git.config().required("open edit submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure edit submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure edit submit author email");
        let before = git
            .head()
            .required("read edit submit HEAD")
            .target()
            .required("edit submit HEAD has an object id");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        fs::write(root.join("src/main.rs"), b"a\nedited\nc\n").required("write edited file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open edit submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open edit submit file");
        let state_path = context.store.lock_path().join("state.json");
        sidecar::write_state(
            &state_path,
            &WorkspaceState {
                version: STATE_VERSION,
                last_known_head: Some(before.to_string()),
                last_reconcile_at: Some("before-submit".to_owned()),
                stale_checkout: None,
            },
        )
        .required("write edit submit workspace state");

        let result = assert_success(
            &render_at(root, ["submit", "-c", "feature", "-d", "Edit tracked file"]),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("edit submit output contains commit id");
        let commit_id = git2::Oid::from_str(commit_id).required("parse edit submit commit id");
        assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);

        let head = git
            .head()
            .required("read edit submit updated HEAD")
            .target()
            .required("updated edit submit HEAD has an object id");
        assert_eq!(head, commit_id);
        assert_ne!(head, before);
        let blob = git
            .find_commit(commit_id)
            .required("find edit submitted commit")
            .tree()
            .required("read edit submitted tree")
            .get_path(Path::new("src/main.rs"))
            .required("find edited file")
            .to_object(&git)
            .required("read edited blob")
            .peel_to_blob()
            .required("read edited blob contents");
        assert_eq!(blob.content(), b"a\nedited\nc\n");

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen edit submit workspace")
            .store
            .read("verify")
            .required("read edit submit pending state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(persisted.changelists["default"].files.is_empty());
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read edited worktree file"),
            b"a\nedited\nc\n"
        );
        assert_eq!(
            sidecar::read_state(
                &state_path,
                WorkspaceState {
                    version: STATE_VERSION,
                    last_known_head: None,
                    last_reconcile_at: None,
                    stale_checkout: None,
                },
            )
            .value
            .last_known_head,
            Some(commit_id.to_string())
        );
    }

    #[test]
    fn submit_refuses_opened_path_with_durable_carried_conflict() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open carried conflict submit repository");
        let mut config = git.config().required("open carried conflict submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure carried conflict submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure carried conflict submit author email");

        let conf_path = root.join("conf.txt");
        fs::write(&conf_path, b"base\n").required("write carried conflict base");
        let mut index = git.index().required("read carried conflict index");
        index
            .add_path(Path::new("conf.txt"))
            .required("stage carried conflict base");
        let tree_id = index
            .write_tree()
            .required("write carried conflict base tree");
        index
            .write()
            .required("persist carried conflict base index");
        let tree = git
            .find_tree(tree_id)
            .required("find carried conflict base tree");
        let parent = git
            .head()
            .required("read carried conflict parent")
            .peel_to_commit()
            .required("peel carried conflict parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create carried conflict signature");
        git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "add carried conflict file",
            &tree,
            &[&parent],
        )
        .required("commit carried conflict base");
        let before = git
            .head()
            .required("read carried conflict submit HEAD")
            .target()
            .required("carried conflict submit HEAD has an object id");

        let marker = b"<<<<<<< carried\nmarker bytes\n=======\nbase\n>>>>>>> incoming\n";
        fs::write(&conf_path, marker).required("write carried conflict markers");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open carried conflict submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "conf.txt".to_owned(),
                    depot_path: "//depot/conf.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open carried conflict file");
        fs::write(
            context.store.lock_path().join("conflicts.json"),
            serde_json::to_vec(&json!({
                "version": 3,
                "conflicts": [{
                    "path": "conf.txt",
                    "cls": [],
                    "base": null,
                    "ours": null,
                    "theirs": null,
                    "createdAt": "seed",
                }],
            }))
            .required("serialize carried conflict store"),
        )
        .required("write carried conflict store");
        let pending_before =
            fs::read(context.store.pending_path()).required("read pending before refusal");

        let output = render_at(root, ["submit", "-d", "Submit conflict file"]);
        let error = assert_failed(&output, "submit");
        assert_eq!(
            error["error"],
            "soda: cannot submit; unresolved carried conflict in conf.txt."
        );
        assert_eq!(
            git.head()
                .required("read carried conflict refusal HEAD")
                .target()
                .required("carried conflict refusal HEAD has an object id"),
            before
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending after refusal"),
            pending_before
        );
        assert_eq!(
            fs::read(&conf_path).required("read carried conflict worktree"),
            marker
        );
        let head_blob = git
            .find_commit(before)
            .required("find carried conflict HEAD")
            .tree()
            .required("read carried conflict HEAD tree")
            .get_path(Path::new("conf.txt"))
            .required("find carried conflict HEAD file")
            .to_object(&git)
            .required("read carried conflict HEAD blob")
            .peel_to_blob()
            .required("read carried conflict HEAD contents");
        assert_eq!(head_blob.content(), b"base\n");
    }

    #[test]
    fn submit_reports_all_overlapping_durable_carried_conflicts() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open multiple carried conflict repository");
        let mut index = git.index().required("read multiple carried conflict index");
        fs::write(root.join("conf.txt"), b"conf base\n")
            .required("write first carried conflict base");
        fs::write(root.join("other.txt"), b"other base\n")
            .required("write second carried conflict base");
        index
            .add_path(Path::new("conf.txt"))
            .required("stage first carried conflict base");
        index
            .add_path(Path::new("other.txt"))
            .required("stage second carried conflict base");
        let tree_id = index
            .write_tree()
            .required("write multiple carried conflict tree");
        index
            .write()
            .required("persist multiple carried conflict index");
        let tree = git
            .find_tree(tree_id)
            .required("find multiple carried conflict tree");
        let parent = git
            .head()
            .required("read multiple carried conflict parent")
            .peel_to_commit()
            .required("peel multiple carried conflict parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create multiple carried conflict signature");
        git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "add multiple carried conflict files",
            &tree,
            &[&parent],
        )
        .required("commit multiple carried conflict files");
        let before = git
            .head()
            .required("read multiple carried conflict HEAD")
            .target()
            .required("multiple carried conflict HEAD has an object id");

        fs::write(
            root.join("conf.txt"),
            b"<<<<<<< carried\nconf marker\n=======\nconf base\n>>>>>>> incoming\n",
        )
        .required("write first carried conflict markers");
        fs::write(
            root.join("other.txt"),
            b"<<<<<<< carried\nother marker\n=======\nother base\n>>>>>>> incoming\n",
        )
        .required("write second carried conflict markers");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open multiple carried conflict workspace");
        for (workspace_path, depot_path) in [
            ("conf.txt", "//depot/conf.txt"),
            ("other.txt", "//depot/other.txt"),
        ] {
            context
                .store
                .open_file(
                    DEFAULT_CHANGELIST,
                    OpenedFile {
                        workspace_path: workspace_path.to_owned(),
                        depot_path: depot_path.to_owned(),
                        action: "edit".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: "1".to_owned(),
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "seed",
                )
                .required("open multiple carried conflict file");
        }
        fs::write(
            context.store.lock_path().join("conflicts.json"),
            serde_json::to_vec(&json!({
                "version": 3,
                "conflicts": [
                    {
                        "path": "conf.txt",
                        "cls": [],
                        "base": null,
                        "ours": null,
                        "theirs": null,
                        "createdAt": "seed",
                    },
                    {
                        "path": "other.txt",
                        "cls": [],
                        "base": null,
                        "ours": null,
                        "theirs": null,
                        "createdAt": "seed",
                    },
                ],
            }))
            .required("serialize multiple carried conflict store"),
        )
        .required("write multiple carried conflict store");
        let pending_before =
            fs::read(context.store.pending_path()).required("read multiple conflict pending");

        let output = render_at(root, ["submit", "-d", "Submit multiple conflict files"]);
        let error = assert_failed(&output, "submit");
        assert_eq!(
            error["error"],
            "soda: cannot submit; unresolved carried conflict in conf.txt, other.txt."
        );
        assert_eq!(
            git.head()
                .required("read multiple carried conflict refusal HEAD")
                .target()
                .required("multiple carried conflict refusal HEAD has an object id"),
            before
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read multiple conflict pending after"),
            pending_before
        );
    }

    #[test]
    fn submit_allows_opened_path_with_unrelated_durable_carried_conflict() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open unrelated conflict submit repository");
        let mut config = git
            .config()
            .required("open unrelated conflict submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure unrelated conflict submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure unrelated conflict submit author email");
        let before = git
            .head()
            .required("read unrelated conflict submit HEAD")
            .target()
            .required("unrelated conflict submit HEAD has an object id");

        fs::write(root.join("src/main.rs"), b"a\nunrelated-safe\nc\n")
            .required("write unrelated conflict edit");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open unrelated conflict submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open unrelated conflict file");
        fs::write(
            context.store.lock_path().join("conflicts.json"),
            serde_json::to_vec(&json!({
                "version": 3,
                "conflicts": [{
                    "path": "other.txt",
                    "cls": [],
                    "base": null,
                    "ours": null,
                    "theirs": null,
                    "createdAt": "seed",
                }],
            }))
            .required("serialize unrelated conflict store"),
        )
        .required("write unrelated conflict store");

        let output = render_at(root, ["submit", "-d", "Submit unrelated conflict file"]);
        let result = assert_success(&output, "submit");
        let commit_id = git2::Oid::from_str(
            result["data"][0]["commit"]
                .as_str()
                .required("unrelated conflict submit output contains commit id"),
        )
        .required("parse unrelated conflict submit commit id");
        assert_ne!(commit_id, before);
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read unrelated conflict worktree"),
            b"a\nunrelated-safe\nc\n"
        );
    }

    #[test]
    fn submit_refuses_present_carry_journal_before_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open carry journal submit repository");
        let mut config = git.config().required("open carry journal submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure carry journal submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure carry journal submit author email");
        let before = git
            .head()
            .required("read carry journal submit HEAD")
            .target()
            .required("carry journal submit HEAD has an object id");

        fs::write(root.join("src/main.rs"), b"a\ncarry-journal\nc\n")
            .required("write carry journal edit");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open carry journal submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open carry journal file");
        fs::write(
            context.store.lock_path().join("carry-journal.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "files": [],
            }))
            .required("serialize carry journal"),
        )
        .required("write carry journal");
        let pending_before =
            fs::read(context.store.pending_path()).required("read carry journal pending before");

        let output = render_at(root, ["submit", "-d", "Submit carry journal file"]);
        let error = assert_failed(&output, "submit");
        assert_eq!(
            error["error"],
            "soda: a previous pull was interrupted with carried work not yet recorded."
        );
        assert_eq!(
            git.head()
                .required("read carry journal refusal HEAD")
                .target()
                .required("carry journal refusal HEAD has an object id"),
            before
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read carry journal pending after"),
            pending_before
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read carry journal worktree"),
            b"a\ncarry-journal\nc\n"
        );
    }

    #[test]
    fn submit_refuses_carry_journal_before_empty_changelist_selection() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open empty carry journal submit workspace");
        fs::write(
            context.store.lock_path().join("carry-journal.json"),
            b"{\"version\":1,\"files\":[]}",
        )
        .required("write empty carry journal");

        let output = render_at(root, ["submit", "-d", "Carry journal precedence"]);
        let error = assert_failed(&output, "submit");
        assert_eq!(
            error["error"],
            "soda: a previous pull was interrupted with carried work not yet recorded."
        );
    }

    #[test]
    #[cfg(unix)]
    fn quality_submit_retains_mode_only_change() {
        use std::os::unix::fs::PermissionsExt;

        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open mode-only submit repository");
        let mut config = git.config().required("open mode-only submit git config");
        config
            .set_bool("core.filemode", true)
            .required("enable mode-only submit filemode");
        config
            .set_str("user.name", "Mode Submit Author")
            .required("configure mode-only submit author name");
        config
            .set_str("user.email", "mode-submit@example.invalid")
            .required("configure mode-only submit author email");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open mode-only submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open mode-only submit file");

        let mode_path = root.join("src/main.rs");
        let mut permissions = fs::metadata(&mode_path)
            .required("read mode-only submit permissions")
            .permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&mode_path, permissions)
            .required("make mode-only submit file executable");

        let result = assert_success(
            &render_at(
                root,
                ["submit", "-c", "feature", "-d", "Submit executable mode"],
            ),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("read mode-only submit commit");
        let commit_id = git2::Oid::from_str(commit_id).required("parse mode-only submit commit id");
        let commit = git
            .find_commit(commit_id)
            .required("find mode-only submit commit");
        let tree = commit.tree().required("read mode-only submit tree");
        let entry = tree
            .get_path(Path::new("src/main.rs"))
            .required("read mode-only submit tree entry");
        assert_eq!(entry.mode(), 0o100755);
        assert_eq!(
            fs::read(&mode_path).required("read mode-only submitted worktree"),
            b"a\nb\nc\n"
        );
    }

    #[test]
    fn submit_commits_only_owned_edit_chunks_and_preserves_unassigned_work() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open partial submit repository");
        let mut config = git.config().required("open partial submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure partial submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure partial submit author email");
        let before = git
            .head()
            .required("read partial submit HEAD")
            .target()
            .required("partial submit HEAD has an object id");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        fs::write(root.join("src/main.rs"), b"A\nb\nC\n").required("write partially edited file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open partial submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open partial submit file");
        let mut pending = context
            .store
            .read("seed")
            .required("read partial submit pending state");
        pending.changelists.insert(
            "sibling".to_owned(),
            PendingChangelist {
                description: "Sibling work".to_owned(),
                files: vec![OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                }],
                created_at: "seed".to_owned(),
                updated_at: "seed".to_owned(),
                blocks: None,
            },
        );
        pending.chunk_ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            }],
        )]));
        sidecar::write_pending(&context.store.pending_path(), &pending)
            .required("write partial submit ownership");
        let result = assert_success(
            &render_at(root, ["submit", "-c", "feature", "-d", "Submit one chunk"]),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("partial submit output contains commit id");
        let commit_id = git2::Oid::from_str(commit_id).required("parse partial submit commit id");
        assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
        assert_ne!(
            git.head()
                .required("read partial submit updated HEAD")
                .target()
                .required("partial submit updated HEAD has an object id"),
            before
        );

        let blob = git
            .find_commit(commit_id)
            .required("find partial submitted commit")
            .tree()
            .required("read partial submitted tree")
            .get_path(Path::new("src/main.rs"))
            .required("find partially submitted file")
            .to_object(&git)
            .required("read partially submitted blob")
            .peel_to_blob()
            .required("read partially submitted blob contents");
        assert_eq!(blob.content(), b"A\nb\nc\n");

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen partial submit workspace")
            .store
            .read("verify")
            .required("read partial submit pending state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(persisted.changelists.contains_key("sibling"));
        assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
        assert!(persisted.chunk_ownership.is_none());
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read preserved partial worktree"),
            b"A\nb\nC\n"
        );
    }

    #[test]
    fn submit_default_auto_discovers_unassigned_chunks_in_named_files() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open default chunk submit repository");
        let mut config = git.config().required("open default chunk submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure default chunk submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure default chunk submit author email");
        assert_success(&render_at(root, ["change", "feature"]), "change");
        fs::write(root.join("src/main.rs"), b"A\nb\nC\n")
            .required("write default and named chunks");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open default chunk submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open default chunk submit file");
        let mut pending = context
            .store
            .read("seed")
            .required("read default chunk submit pending");
        pending.chunk_ownership = Some(BTreeMap::from([(
            "//depot/src/main.rs".to_owned(),
            vec![ChunkAssignment {
                head_start: 0,
                head_lines: 1,
                cl: "feature".to_owned(),
                sig: None,
            }],
        )]));
        sidecar::write_pending(&context.store.pending_path(), &pending)
            .required("write default chunk ownership");

        let result = assert_success(
            &render_at(root, ["submit", "-d", "Submit unassigned default chunk"]),
            "submit",
        );
        let commit_id = git2::Oid::from_str(
            result["data"][0]["commit"]
                .as_str()
                .required("default chunk submit output contains commit id"),
        )
        .required("parse default chunk submit commit id");
        let blob = git
            .find_commit(commit_id)
            .required("find default chunk submitted commit")
            .tree()
            .required("read default chunk submitted tree")
            .get_path(Path::new("src/main.rs"))
            .required("find default chunk submitted file")
            .to_object(&git)
            .required("read default chunk submitted blob")
            .peel_to_blob()
            .required("read default chunk submitted blob contents");
        assert_eq!(blob.content(), b"a\nb\nC\n");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read named chunk worktree"),
            b"A\nb\nC\n"
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen default chunk submit workspace")
            .store
            .read("verify")
            .required("read default chunk submit state");
        assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
        assert_eq!(persisted.changelists["feature"].files.len(), 1);
        assert_eq!(
            persisted
                .chunk_ownership
                .as_ref()
                .required("retain named chunk ownership")["//depot/src/main.rs"][0]
                .cl,
            "feature"
        );
    }

    #[test]
    fn submit_prunes_consumed_sibling_opens_but_preserves_partial_work() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open sibling cleanup repository");
        let mut config = git.config().required("open sibling cleanup config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure sibling cleanup author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure sibling cleanup author email");
        assert_success(&render_at(root, ["change", "feature"]), "change");
        fs::write(root.join("src/main.rs"), b"submitted\n").required("write sibling cleanup file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open sibling cleanup workspace");
        let opened = OpenedFile {
            workspace_path: "src/main.rs".to_owned(),
            depot_path: "//depot/src/main.rs".to_owned(),
            action: "edit".to_owned(),
            file_type: "text".to_owned(),
            have_rev: "1".to_owned(),
            opened_at: "seed".to_owned(),
            auto: None,
            moved_from: None,
        };
        context
            .store
            .open_file("feature", opened.clone(), "seed")
            .required("open sibling cleanup source file");
        let mut pending = context
            .store
            .read("seed")
            .required("read sibling cleanup pending");
        pending.changelists.insert(
            "sibling".to_owned(),
            PendingChangelist {
                description: "Sibling work".to_owned(),
                files: vec![opened],
                created_at: "seed".to_owned(),
                updated_at: "seed".to_owned(),
                blocks: None,
            },
        );
        sidecar::write_pending(&context.store.pending_path(), &pending)
            .required("write sibling cleanup pending");

        let result = assert_success(
            &render_at(
                root,
                ["submit", "-c", "feature", "-d", "Submit sibling cleanup"],
            ),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("sibling cleanup output contains commit id");
        let commit_id = git2::Oid::from_str(commit_id).required("parse sibling cleanup commit id");
        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen sibling cleanup workspace")
            .store
            .read("verify")
            .required("read sibling cleanup result");
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(!persisted.changelists.contains_key("sibling"));
        assert_eq!(
            git.head()
                .required("read sibling cleanup HEAD")
                .target()
                .required("sibling cleanup HEAD has an object id"),
            commit_id
        );
    }

    #[cfg(windows)]
    fn legacy_case_submit_repository() -> TestRepository {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open legacy case repository");
        let mut config = git.config().required("open legacy case config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure legacy case author");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure legacy case email");
        fs::write(root.join("README.md"), b"original\n").required("write canonical tracked path");
        let mut index = git.index().required("read legacy case index");
        index
            .add_path(Path::new("README.md"))
            .required("stage canonical tracked path");
        index.write().required("persist canonical tracked path");
        repository.commit_current_index("Track canonical path");
        fs::write(root.join("README.md"), b"edited\n").required("edit canonical tracked path");
        fs::write(root.join("Cargo.toml"), b"manifest\n").required("write canonical added path");
        fs::write(root.join("Cargo.lock"), b"lock\n").required("write canonical added lock");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open legacy case workspace");
        let revision = git
            .head()
            .required("read legacy case HEAD")
            .peel_to_tree()
            .required("read legacy case tree")
            .get_path(Path::new("README.md"))
            .required("read canonical tracked revision")
            .id()
            .to_string();
        for (path, action, have_rev) in [
            ("readme.md", "edit", revision.as_str()),
            ("cargo.toml", "add", "0"),
            ("cargo.lock", "add", "0"),
        ] {
            context
                .store
                .open_file(
                    DEFAULT_CHANGELIST,
                    OpenedFile {
                        workspace_path: path.to_owned(),
                        depot_path: format!("//depot/{path}"),
                        action: action.to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: have_rev.to_owned(),
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "seed",
                )
                .required("open legacy folded path");
        }
        repository
    }

    #[cfg(windows)]
    #[test]
    fn submit_preserves_legacy_case_paths() {
        let repository = legacy_case_submit_repository();
        let root = repository.path.as_path();
        let output = render_at(root, ["submit", "-d", "Submit canonical paths"]);
        let result = assert_success(&output, "submit");
        let commit = Oid::from_str(
            result["data"][0]["commit"]
                .as_str()
                .required("read canonical submit commit"),
        )
        .required("parse canonical submit commit");
        let git = Repository::open(root).required("open canonical submitted repository");
        assert_eq!(
            submitted_paths(&git, commit),
            vec!["Cargo.lock", "Cargo.toml", "README.md"]
        );
        let tree = git
            .find_commit(commit)
            .required("read canonical submitted commit")
            .tree()
            .required("read canonical submitted tree");
        for (path, bytes) in [
            ("Cargo.lock", b"lock\n".as_slice()),
            ("Cargo.toml", b"manifest\n".as_slice()),
            ("README.md", b"edited\n".as_slice()),
        ] {
            let blob = tree
                .get_path(Path::new(path))
                .required("find canonical submitted path")
                .to_object(&git)
                .required("read canonical submitted object")
                .peel_to_blob()
                .required("read canonical submitted blob");
            assert_eq!(blob.content(), bytes);
        }
        let status = json_output(&render_at(root, ["status"]));
        assert_eq!(status["data"]["summary"]["clean"], true, "{status}");
    }

    #[cfg(windows)]
    #[test]
    fn submit_preserves_legacy_case_index_on_refusal() {
        let repository = legacy_case_submit_repository();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open canonical staged repository");
        fs::write(root.join("README.md"), b"staged\n").required("write staged canonical bytes");
        let mut index = git.index().required("read canonical staging index");
        index
            .add_path(Path::new("README.md"))
            .required("stage canonical bytes");
        index.write().required("persist canonical staging index");
        fs::write(root.join("README.md"), b"working\n").required("write separate working bytes");
        let before = index
            .iter()
            .map(|entry| (entry.path, entry.id))
            .collect::<Vec<_>>();
        let output = render_at(root, ["submit", "-d", "Reject staged canonical path"]);
        let mut after_index = git.index().required("read index after canonical refusal");
        after_index
            .read(true)
            .required("reload index after canonical refusal");
        let after = after_index
            .iter()
            .map(|entry| (entry.path, entry.id))
            .collect::<Vec<_>>();
        assert_eq!(
            (
                output.exit_code,
                json_output(&output)["error"].clone(),
                after
            ),
            (
                COMMAND_ERROR_EXIT_CODE,
                json!("soda: //depot/readme.md - has staged changes in the git index."),
                before,
            )
        );
    }

    #[test]
    fn submit_rejects_opened_staged_index_changes_without_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open staged submit repository");
        let mut config = git.config().required("open staged submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure staged submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure staged submit author email");
        fs::write(root.join("src/main.rs"), b"staged\n").required("write staged submit file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open staged submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open staged submit file");
        let mut index = git.index().required("read staged submit index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage opened submit file");
        index.write().required("write staged submit index");

        let pending_before =
            fs::read(context.store.pending_path()).required("read pending before staged refusal");
        let head_before = git
            .head()
            .required("read HEAD before staged refusal")
            .target()
            .required("HEAD before staged refusal has an object id");
        let output = render_at(root, ["submit", "-d", "Staged edit"]);
        assert_failed(&output, "submit");
        assert_eq!(
            json_output(&output)["error"],
            "soda: //depot/src/main.rs - has staged changes in the git index."
        );
        assert_eq!(
            json_output(&output)["hint"],
            "Inspect staged content before changing the index; sd doctor fix preserves staged changes. Soda submits changelists, not Git staging."
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending after staged refusal"),
            pending_before
        );
        assert_eq!(
            git.head()
                .required("read HEAD after staged refusal")
                .target()
                .required("HEAD after staged refusal has an object id"),
            head_before
        );
    }

    #[test]
    fn submit_allows_unrelated_staged_index_changes() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open unrelated staged submit repository");
        let mut config = git.config().required("open unrelated staged submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure unrelated staged submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure unrelated staged submit author email");
        fs::write(root.join("src/main.rs"), b"submitted\n")
            .required("write unrelated staged submit file");
        fs::write(root.join("src/unrelated.rs"), b"unrelated\n")
            .required("write unrelated staged path");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open unrelated staged submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open unrelated staged submit file");
        let mut index = git.index().required("read unrelated staged submit index");
        index
            .add_path(Path::new("src/unrelated.rs"))
            .required("stage unrelated path");
        index
            .write()
            .required("write unrelated staged submit index");

        let result = assert_success(
            &render_at(root, ["submit", "-d", "Submit with unrelated staged path"]),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("unrelated staged submit output contains commit id");
        let commit_id =
            git2::Oid::from_str(commit_id).required("parse unrelated staged submit commit id");
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
        let tree = git
            .find_commit(commit_id)
            .required("find unrelated staged submit commit")
            .tree()
            .required("read unrelated staged submit tree");
        assert!(tree.get_path(Path::new("src/main.rs")).is_ok());
        assert!(tree.get_path(Path::new("src/unrelated.rs")).is_err());
        assert!(git
            .index()
            .required("read index after unrelated staged submit")
            .get_path(Path::new("src/unrelated.rs"), 0)
            .is_some());
    }

    #[test]
    fn submit_deletes_tracked_files_and_clears_pending_state() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open delete submit repository");
        let mut config = git.config().required("open delete submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure delete submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure delete submit author email");
        let before = git
            .head()
            .required("read delete submit HEAD")
            .target()
            .required("delete submit HEAD has an object id");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert!(root.join("src/main.rs").exists());
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open delete submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open delete submit file");

        let result = assert_success(
            &render_at(
                root,
                ["submit", "-c", "feature", "-d", "Delete tracked file"],
            ),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("delete submit output contains commit id");
        let commit_id = git2::Oid::from_str(commit_id).required("parse delete submit commit id");
        assert_eq!(result["data"][0]["submittedChange"], commit_id.to_string());
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);

        let head = git
            .head()
            .required("read delete submit updated HEAD")
            .target()
            .required("updated delete submit HEAD has an object id");
        assert_eq!(head, commit_id);
        assert_ne!(head, before);
        let commit = git
            .find_commit(commit_id)
            .required("find delete submitted commit");
        assert_eq!(
            commit.parent_id(0).required("read delete submitted parent"),
            before
        );
        assert_eq!(
            commit.message().required("read delete submitted message"),
            "Delete tracked file"
        );
        assert!(commit
            .tree()
            .required("read delete submitted tree")
            .get_path(Path::new("src/main.rs"))
            .is_err());

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen delete submit workspace")
            .store
            .read("verify")
            .required("read delete submit pending state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert!(persisted.changelists["default"].files.is_empty());
        assert!(!root.join("src/main.rs").exists());
    }

    #[test]
    fn quality_submit_uses_discovered_root() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open discovered-root submit repository");
        let mut config = git.config().required("open discovered-root submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure discovered-root submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure discovered-root submit author email");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open discovered-root submit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open discovered-root submit file");

        let nested_dir = root.join("src/src");
        fs::create_dir_all(&nested_dir).required("create discovered-root nested directory");
        let sentinel = nested_dir.join("main.rs");
        fs::write(&sentinel, b"unrelated sentinel").required("write discovered-root sentinel");

        let invocation_dir = root.join("src");
        let result = assert_success(
            &render_at(
                &invocation_dir,
                [
                    "submit",
                    "-c",
                    "feature",
                    "-d",
                    "Delete tracked file from subdirectory",
                ],
            ),
            "submit",
        );
        let commit_id = result["data"][0]["commit"]
            .as_str()
            .required("discovered-root submit output contains commit id");
        let commit_id =
            git2::Oid::from_str(commit_id).required("parse discovered-root submit commit id");
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/main.rs"]);
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(
            fs::read(&sentinel).required("read discovered-root sentinel"),
            b"unrelated sentinel"
        );
    }

    #[test]
    fn submit_rejects_invalid_pending_state_without_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submit refusal repository");
        let mut config = git
            .config()
            .required("open submit refusal repository config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure submit refusal author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure submit refusal author email");
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "integrate".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open unsupported submit file");
        let pending_before =
            fs::read(context.store.pending_path()).required("read pending before refusal");
        let head_before = git
            .head()
            .required("read HEAD before refusal")
            .target()
            .required("HEAD before refusal has an object id");

        let unsupported = render_at(root, ["submit", "-d", "Unsupported edit"]);
        assert_failed(&unsupported, "submit");
        assert_eq!(
            json_output(&unsupported)["error"],
            "soda: submit does not support action 'integrate' for src/main.rs"
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending after refusal"),
            pending_before
        );
        assert_eq!(
            git.head()
                .required("read HEAD after refusal")
                .target()
                .required("HEAD after refusal has an object id"),
            head_before
        );

        assert_success(&render_at(root, ["change", "empty"]), "change");
        let empty = render_at(root, ["submit", "-c", "empty"]);
        assert_failed(&empty, "submit");
        assert_eq!(
            json_output(&empty)["error"],
            "soda: changelist empty has no files to submit"
        );

        let unknown = render_at(root, ["submit", "-c", "missing"]);
        assert_failed(&unknown, "submit");
        assert_eq!(
            json_output(&unknown)["error"],
            "soda: changelist 'missing' does not exist"
        );
    }

    #[test]
    fn submit_auto_discovers_default_files() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open auto submit repository");
        let mut config = git.config().required("open auto submit repository config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure auto submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure auto submit author email");
        fs::write(root.join("src/auto-submit.txt"), b"auto submit\n")
            .required("write auto-discovered submit file");
        crate::workspace_init::cli_workspace(root, "seed").required("open auto submit workspace");

        let submitted = render_at(
            root,
            ["submit", "-d", "Submit auto-discovered default files"],
        );

        assert_success(&submitted, "submit");
        assert_eq!(
            git.head()
                .required("read auto submit HEAD")
                .peel_to_tree()
                .required("read auto submit tree")
                .get_path(Path::new("src/auto-submit.txt"))
                .required("find auto-submitted file")
                .to_object(&git)
                .required("read auto-submitted object")
                .peel_to_blob()
                .required("read auto-submitted blob")
                .content(),
            b"auto submit\n"
        );
    }

    #[test]
    fn submit_auto_discovers_renames_as_delete_and_add() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open auto rename submit repository");
        let mut config = git
            .config()
            .required("open auto rename submit repository config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure auto rename submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure auto rename submit author email");
        fs::rename(root.join("src/main.rs"), root.join("src/renamed.rs"))
            .required("rename auto-submitted file");
        crate::workspace_init::cli_workspace(root, "seed")
            .required("open auto rename submit workspace");

        let submitted = render_at(root, ["submit", "-d", "Submit auto-discovered rename"]);

        assert_success(&submitted, "submit");
        let tree = git
            .head()
            .required("read auto rename submit HEAD")
            .peel_to_tree()
            .required("read auto rename submit tree");
        assert!(tree.get_path(Path::new("src/main.rs")).is_err());
        assert_eq!(
            tree.get_path(Path::new("src/renamed.rs"))
                .required("find auto-submitted renamed file")
                .to_object(&git)
                .required("read auto-submitted renamed object")
                .peel_to_blob()
                .required("read auto-submitted renamed blob")
                .content(),
            b"a\nb\nc\n"
        );
    }

    #[test]
    fn submit_requires_default_description_repository_metadata_and_attached_head() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submit description repository");
        let mut config = git
            .config()
            .required("open submit description repository config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure submit description author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure submit description author email");
        let added_path = root.join("src/default-added.txt");
        fs::write(&added_path, b"default submit\n").required("write default submit file");
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open submit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/default-added.txt".to_owned(),
                    depot_path: "//depot/src/default-added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open default submit file");
        let pending_before = fs::read(context.store.pending_path())
            .required("read pending before description refusal");

        let missing_description = render_at(root, ["submit"]);
        assert_failed(&missing_description, "submit");
        assert_eq!(
            json_output(&missing_description)["error"],
            "soda: submitting the default changelist requires a real description"
        );
        assert_eq!(
            fs::read(context.store.pending_path())
                .required("read pending after description refusal"),
            pending_before
        );

        let repository_without_metadata = TestRepository::new();
        let missing_root = repository_without_metadata.path.as_path();
        let missing_git =
            Repository::open(missing_root).required("open missing identity repository");
        let mut missing_config = missing_git
            .config()
            .required("open missing identity config");
        // A local blank value masks inherited identity without changing global configuration.
        missing_config
            .set_str("user.name", "")
            .required("mask inherited submit author name");
        missing_config
            .set_str("user.email", "")
            .required("mask inherited submit author email");
        let missing_path = missing_root.join("src/missing-metadata.txt");
        fs::write(&missing_path, b"missing metadata\n").required("write missing metadata file");
        assert_success(&render_at(missing_root, ["change", "feature"]), "change");
        let missing_context = crate::workspace_init::cli_workspace(missing_root, "seed")
            .required("open missing metadata workspace");
        missing_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/missing-metadata.txt".to_owned(),
                    depot_path: "//depot/src/missing-metadata.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open missing metadata file");
        let missing_metadata = render_at(
            missing_root,
            ["submit", "-c", "feature", "-d", "Missing metadata"],
        );
        assert_failed(&missing_metadata, "submit");
        assert_eq!(
            json_output(&missing_metadata)["error"],
            "soda: repository user.name is not configured"
        );
        missing_config
            .set_str("user.name", "Submit Author")
            .required("configure name for missing email guard");
        let missing_email = render_at(
            missing_root,
            ["submit", "-c", "feature", "-d", "Missing email"],
        );
        assert_failed(&missing_email, "submit");
        assert_eq!(
            json_output(&missing_email)["error"],
            "soda: repository user.email is not configured"
        );

        let detached_repository = TestRepository::new();
        let detached_root = detached_repository.path.as_path();
        let detached_git =
            Repository::open(detached_root).required("open detached submit repository");
        let mut detached_config = detached_git
            .config()
            .required("open detached submit config");
        detached_config
            .set_str("user.name", "Submit Author")
            .required("configure detached submit author name");
        detached_config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure detached submit author email");
        let detached_path = detached_root.join("src/detached.txt");
        fs::write(&detached_path, b"detached submit\n").required("write detached submit file");
        assert_success(&render_at(detached_root, ["change", "feature"]), "change");
        let detached_context = crate::workspace_init::cli_workspace(detached_root, "seed")
            .required("open detached submit workspace");
        detached_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/detached.txt".to_owned(),
                    depot_path: "//depot/src/detached.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open detached submit file");
        let detached_head = detached_git
            .head()
            .required("read detached submit HEAD")
            .target()
            .required("detached submit HEAD has an object id");
        detached_git
            .set_head_detached(detached_head)
            .required("detach submit test HEAD");
        let detached = render_at(
            detached_root,
            ["submit", "-c", "feature", "-d", "Detached submit"],
        );
        assert_failed(&detached, "submit");
        assert_eq!(
            json_output(&detached)["error"],
            "soda: cannot submit on detached HEAD"
        );
    }

    #[test]
    fn submit_on_active_named_stream_advances_its_head_and_preserves_other_work() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open named-stream submit repository");
        let mut config = git.config().required("open named-stream submit config");
        config
            .set_str("user.name", "Submit Author")
            .required("configure named-stream submit author name");
        config
            .set_str("user.email", "submit-author@example.invalid")
            .required("configure named-stream submit author email");

        assert_success(
            &render_at(root, ["stream", "create", "feature-x"]),
            "stream",
        );
        assert_success(&render_at(root, ["change", "submitted"]), "change");
        assert_success(&render_at(root, ["change", "pending"]), "change");

        let submitted_path = root.join("src/submitted.txt");
        fs::write(&submitted_path, b"submitted\n").required("write named-stream submit file");
        let pending_path = root.join("src/pending.txt");
        fs::write(&pending_path, b"pending\n").required("write unrelated pending file");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open named-stream submit workspace");
        context
            .store
            .open_file(
                "submitted",
                OpenedFile {
                    workspace_path: "src/submitted.txt".to_owned(),
                    depot_path: "//depot/src/submitted.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open named-stream submit file");
        context
            .store
            .open_file(
                "pending",
                OpenedFile {
                    workspace_path: "src/pending.txt".to_owned(),
                    depot_path: "//depot/src/pending.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open unrelated pending file");

        let output = render_at(
            root,
            ["submit", "-c", "submitted", "-d", "Named stream submit"],
        );
        assert_eq!(output.exit_code, SUCCESS_EXIT_CODE, "{}", output.stdout);
        let result = json_output(&output);
        assert_eq!(result["ok"], true);
        let commit_id = Oid::from_str(
            result["data"][0]["commit"]
                .as_str()
                .required("read named-stream submitted commit"),
        )
        .required("parse named-stream submitted commit");

        let git = Repository::open(root).required("reopen named-stream submit repository");
        let head = git.head().required("read named-stream submit HEAD");
        assert!(!head.is_branch(), "named-stream HEAD must stay detached");
        assert_eq!(head.target(), Some(commit_id));
        let stream_ref = git
            .find_reference("refs/sd/streams/feature-x")
            .required("read named-stream reference");
        assert_eq!(stream_ref.target(), Some(commit_id));

        let paths = crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root());
        let stream_state: Value = serde_json::from_slice(
            &fs::read(paths.streams_path()).required("read named-stream state"),
        )
        .required("parse named-stream state");
        assert_eq!(
            stream_state["streams"]["feature-x"]["tip"],
            commit_id.to_string()
        );
        assert_eq!(submitted_paths(&git, commit_id), vec!["src/submitted.txt"]);
        assert_eq!(
            fs::read(&pending_path).required("read unrelated pending file"),
            b"pending\n"
        );
        let pending = context
            .store
            .read("after submit")
            .required("read pending state after named-stream submit");
        assert_eq!(
            pending.changelists["pending"].files[0].workspace_path,
            "src/pending.txt"
        );
    }

    #[test]
    fn revert_deletes_added_file_and_leaves_workspace_clean() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        let added_path = root.join("src/added.txt");
        fs::write(&added_path, b"new file\n").required("write added file");

        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/added.txt".to_owned(),
                    depot_path: "//depot/src/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open added file");

        let result = assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
        assert_eq!(
            result["data"],
            json!([{
                "path": "src/added.txt",
                "action": "reverted",
                "cl": "feature",
                "was": "add",
            }])
        );
        assert_eq!(
            fs::read(&added_path)
                .expect_err("reverted addition must be absent")
                .kind(),
            io::ErrorKind::NotFound
        );
        let status = assert_success(&render_at(root, ["status"]), "status");
        assert_eq!(status["data"]["summary"]["clean"], true);
        assert_eq!(status["data"]["summary"]["added"], 0);
        assert_eq!(status["data"]["summary"]["opened"], 0);
    }

    #[test]
    fn undo_noop_settle_revert_does_not_record_history() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open no-op workspace");

        let result = assert_success(&render_at(root, ["revert", "-a"]), "revert");

        assert_eq!(result["data"], json!([]));
        let history =
            read_history(context.store.undo_history_path()).required("read no-op undo history");
        assert!(history.undo.is_empty());
        assert!(history.redo.is_empty());
    }

    #[test]
    fn revert_opened_files_records_undo_history_and_clears_redo() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let added_path = root.join("src/added.txt");
        fs::write(&added_path, b"new file\n").required("write undo revert file");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open undo revert workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/added.txt".to_owned(),
                    depot_path: "//depot/src/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open undo revert file");

        let retained_stash = context.store.undo_snapshot_root().join("redo-stash");
        fs::create_dir_all(&retained_stash).required("create retained redo stash");
        write_history(
            context.store.undo_history_path(),
            &UndoHistory {
                extra: BTreeMap::new(),
                version: UNDO_VERSION,
                undo: Vec::new(),
                redo: vec![UndoOperation {
                    extra: BTreeMap::new(),
                    event_id: "redo-event".to_owned(),
                    command: "edit".to_owned(),
                    argv: vec!["src/added.txt".to_owned()],
                    worktree: context.worktree.clone(),
                    status: UndoStatus::Ok,
                    recorded_at: "before-revert".to_owned(),
                    before: UndoSnapshotRef {
                        file: context
                            .store
                            .undo_snapshot_root()
                            .join("redo-before")
                            .to_string_lossy()
                            .into_owned(),
                        rel: "snapshot".to_owned(),
                        state_hash: "redo-before".to_owned(),
                    },
                    after: UndoSnapshotRef {
                        file: context
                            .store
                            .undo_snapshot_root()
                            .join("redo-after")
                            .to_string_lossy()
                            .into_owned(),
                        rel: "snapshot".to_owned(),
                        state_hash: "redo-after".to_owned(),
                    },
                    worktree_extra: None,
                    stash: Some(UndoSnapshotRef {
                        file: retained_stash.to_string_lossy().into_owned(),
                        rel: "snapshot".to_owned(),
                        state_hash: "redo-stash".to_owned(),
                    }),
                }],
                stashes: None,
            },
        )
        .required("write redo history fixture");

        let result = assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
        assert_eq!(
            result["data"],
            json!([{
                "path": "src/added.txt",
                "action": "reverted",
                "cl": DEFAULT_CHANGELIST,
                "was": "add",
            }])
        );
        let history =
            read_history(context.store.undo_history_path()).required("read revert undo history");
        assert_eq!(history.redo, Vec::new());
        assert_eq!(history.undo.len(), 1);
        assert_eq!(history.undo[0].command, "revert");
        assert_eq!(
            history
                .stashes
                .as_ref()
                .required("read retained redo stash")[0]
                .event_id,
            "redo-event"
        );
        assert!(retained_stash.exists());
        assert_eq!(
            fs::read(&added_path)
                .expect_err("reverted undo addition must be absent")
                .kind(),
            io::ErrorKind::NotFound
        );
    }

    #[test]
    fn targeted_opened_revert_scopes_undo_payload_and_preserves_unrelated_drift() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open scoped revert repository");
        fs::write(root.join(".git/info/exclude"), b".sd/\n")
            .required("ignore soda workspace in scoped revert test");
        commit_child(&git, root, "src/other.rs", b"other base\n");
        let head = git
            .head()
            .required("read scoped revert HEAD")
            .target()
            .required("scoped revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find scoped revert HEAD")
            .tree()
            .required("read scoped revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read scoped revert main entry")
            .id()
            .to_string();
        fs::write(root.join("src/main.rs"), b"changed main\n").required("write scoped main edit");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open scoped revert workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open scoped main edit");
        fs::write(root.join("src/other.rs"), b"raw other before\n")
            .required("write unrelated raw edit");

        assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        let history_path = context.store.undo_history_path();
        let history = read_history(&history_path).required("read scoped revert history");
        let operation = history.undo.last().required("scoped revert history entry");
        let before_manifest = read_snapshot_manifest(Path::new(&operation.before.file))
            .required("read scoped before");
        let after_manifest =
            read_snapshot_manifest(Path::new(&operation.after.file)).required("read scoped after");
        assert_eq!(
            before_manifest
                .worktree_files
                .iter()
                .map(|reference| reference.rel.clone())
                .collect::<Vec<_>>(),
            vec!["worktree/src/main.rs"]
        );
        assert_eq!(
            after_manifest
                .worktree_files
                .iter()
                .map(|reference| reference.rel.clone())
                .collect::<Vec<_>>(),
            vec!["worktree/src/main.rs"]
        );
        assert_eq!(operation.worktree_extra, Some(json!(["src/main.rs"])));

        fs::write(root.join("src/other.rs"), b"raw other after revert\n")
            .required("write unrelated drift after revert");
        let event_id = operation.event_id.clone();
        assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read restored main"),
            b"changed main\n"
        );
        assert_eq!(
            fs::read(root.join("src/other.rs")).required("read preserved unrelated drift"),
            b"raw other after revert\n"
        );

        let redo_id = read_history(&history_path)
            .required("read scoped redo history")
            .redo
            .last()
            .required("scoped redo history entry")
            .event_id
            .clone();
        assert_success(&render_at(root, ["redo", redo_id.as_str()]), "redo");
        assert_eq!(
            fs::read(root.join("src/other.rs")).required("read preserved redo drift"),
            b"raw other after revert\n"
        );
    }

    #[test]
    fn undo_redo_revert_command_round_trip() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open undo redo repository");
        let mut config = git.config().required("open undo redo config");
        config
            .set_str("core.autocrlf", "false")
            .required("configure undo redo autocrlf");
        fs::write(root.join(".git/info/exclude"), b".sd/\n")
            .required("ignore soda workspace in undo redo test");
        let added_path = root.join("src/added.txt");
        fs::write(&added_path, b"added file\n").required("write undo redo file");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open undo redo revert workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/added.txt".to_owned(),
                    depot_path: "//depot/src/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open undo redo revert file");

        assert_success(&render_at(root, ["revert", "src/added.txt"]), "revert");
        let history_path = context.store.undo_history_path();
        let event_id = read_history(&history_path)
            .required("read undo redo event")
            .undo
            .last()
            .required("undo redo event exists")
            .event_id
            .clone();
        let pending_path = context.store.pending_path();
        let pending_after_revert = fs::read(&pending_path).required("read pending after revert");
        assert_eq!(
            fs::read(&added_path)
                .expect_err("reverted round-trip addition must be absent")
                .kind(),
            io::ErrorKind::NotFound
        );
        fs::write(&added_path, b"addition drift\n").required("write scoped undo redo drift");
        fs::write(root.join("src/main.rs"), b"drift\n").required("write undo redo drift");
        let pending_before_preview =
            fs::read(&pending_path).required("read pending before undo preview");
        let history_before_preview =
            fs::read(&history_path).required("read history before undo preview");
        let redo_before_preview = read_history(&history_path)
            .required("read redo before undo preview")
            .redo;

        let preview = assert_success(&render_at(root, ["undo", event_id.as_str(), "-n"]), "undo");
        assert_eq!(preview["data"]["eventId"], event_id);
        assert_eq!(preview["data"]["dryRun"], true);
        assert_eq!(preview["data"]["stashedWorkspaceChanges"], Value::Null);
        assert_eq!(preview["data"]["wouldStashWorkspaceChanges"], true);
        assert_eq!(
            fs::read(&pending_path).required("read pending after undo preview"),
            pending_before_preview
        );
        assert_eq!(
            fs::read(&history_path).required("read history after undo preview"),
            history_before_preview
        );
        assert_eq!(
            read_history(&history_path)
                .required("read redo after undo preview")
                .redo,
            redo_before_preview
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read drift after undo preview"),
            b"drift\n"
        );
        assert_eq!(
            fs::read(&added_path).required("read scoped drift after undo preview"),
            b"addition drift\n"
        );

        let mut history_with_non_top =
            read_history(&history_path).required("read history for non-top undo");
        let mut synthetic_top = history_with_non_top
            .undo
            .last()
            .required("read undo operation for non-top undo")
            .clone();
        synthetic_top.event_id = "synthetic-top".to_owned();
        history_with_non_top.undo.push(synthetic_top);
        write_history(&history_path, &history_with_non_top).required("write non-top undo history");
        let non_top = assert_failed(&render_at(root, ["undo", event_id.as_str()]), "undo");
        assert!(non_top["error"]
            .as_str()
            .required("read non-top undo error")
            .contains("does not match"));
        history_with_non_top.undo.pop();
        write_history(&history_path, &history_with_non_top)
            .required("restore undo history after non-top refusal");

        let undo = assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
        assert_eq!(undo["data"]["eventId"], event_id);
        assert_eq!(undo["data"]["dryRun"], false);
        assert_eq!(undo["data"]["stashedWorkspaceChanges"], "snapshot");
        assert_eq!(undo["data"]["wouldStashWorkspaceChanges"], false);
        assert_eq!(undo["data"]["redoneBy"], "sd redo");
        assert_eq!(
            fs::read(&added_path).required("read original addition after undo"),
            b"added file\n"
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read main after undo"),
            b"drift\n"
        );
        assert_ne!(
            fs::read(&pending_path).required("read pending after undo"),
            pending_after_revert
        );

        let redo = assert_success(&render_at(root, ["redo", event_id.as_str()]), "redo");
        assert_eq!(redo["data"]["eventId"], event_id);
        assert_eq!(redo["data"]["dryRun"], false);
        assert_eq!(redo["data"]["restoredWorkspaceChanges"], "snapshot");
        assert_eq!(redo["data"]["wouldStashWorkspaceChanges"], false);
        assert_eq!(redo["data"]["undoneBy"], "sd undo");
        assert_eq!(
            fs::read(&added_path).required("read restored addition drift after redo"),
            b"addition drift\n"
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read main after redo"),
            b"drift\n"
        );
        assert_eq!(
            fs::read(&pending_path).required("read pending after redo"),
            pending_after_revert
        );
        let final_history = read_history(&history_path).required("read final undo redo history");
        assert!(final_history.redo.is_empty());
        assert_eq!(
            final_history
                .undo
                .last()
                .required("read final undo operation")
                .event_id,
            event_id
        );
    }

    #[test]
    fn history_move_resolves_repository_from_subdirectory() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        cli_workspace(root, "seed").required("initialize subdirectory history workspace");
        let subdir = root.join("src");
        fs::create_dir_all(&subdir).required("create repository subdirectory");

        let rejected = assert_failed(
            &render_at(&subdir, ["undo", "unknown-history-event"]),
            "undo",
        );
        assert!(
            rejected["error"]
                .as_str()
                .is_some_and(|error| error.contains("nothing to undo")),
            "subdirectory undo must resolve repository history: {rejected}"
        );
    }

    #[test]
    fn workspace_context_recovers_payload_applied_history_restore_on_startup() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open startup recovery workspace");
        let history_path = context.store.undo_history_path();
        let journal_path = crate::undo::history_restore_journal_path(&history_path);
        let history_before = UndoHistory::default();
        let operation = UndoOperation {
            extra: BTreeMap::new(),
            event_id: "event-startup-recovery".to_owned(),
            command: "revert".to_owned(),
            argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
            worktree: "main".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
            before: UndoSnapshotRef {
                file: "before".to_owned(),
                rel: "before".to_owned(),
                state_hash: "before".to_owned(),
            },
            after: UndoSnapshotRef {
                file: "after".to_owned(),
                rel: "after".to_owned(),
                state_hash: "after".to_owned(),
            },
            worktree_extra: None,
            stash: None,
        };
        let history_after = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: Vec::new(),
            redo: vec![operation],
            stashes: None,
        };
        write_history(&history_path, &history_before).required("write startup recovery history");
        write_history_restore_journal(
            &journal_path,
            &HistoryRestoreJournal {
                version: HISTORY_RESTORE_JOURNAL_VERSION,
                direction: HistoryDirection::Undo,
                event_id: "event-startup-recovery".to_owned(),
                history_path: history_path.to_string_lossy().into_owned(),
                snapshot_dir: root
                    .join(".sd/journal/undo/snapshots/event-startup-recovery-before")
                    .to_string_lossy()
                    .into_owned(),
                phase: HistoryRestoreJournalPhase::PayloadApplied,
                history_before: history_before.clone(),
                history_after: history_after.clone(),
            },
        )
        .required("write startup recovery journal");

        crate::workspace_init::cli_workspace(root, "recover").required("recover startup history");

        assert_eq!(
            read_history(&history_path).required("read recovered startup history"),
            history_after
        );
        assert!(!journal_path.exists());
    }

    #[test]
    fn prepared_history_restore_fails_closed_without_moving_history_on_startup() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open prepared recovery workspace");
        let history_path = context.store.undo_history_path();
        let journal_path = crate::undo::history_restore_journal_path(&history_path);
        let operation = UndoOperation {
            extra: BTreeMap::new(),
            event_id: "event-prepared-recovery".to_owned(),
            command: "revert".to_owned(),
            argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
            worktree: "main".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
            before: UndoSnapshotRef {
                file: "before".to_owned(),
                rel: "before".to_owned(),
                state_hash: "before".to_owned(),
            },
            after: UndoSnapshotRef {
                file: "after".to_owned(),
                rel: "after".to_owned(),
                state_hash: "after".to_owned(),
            },
            worktree_extra: None,
            stash: None,
        };
        let history_before = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: vec![operation.clone()],
            redo: Vec::new(),
            stashes: None,
        };
        let history_after = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: Vec::new(),
            redo: vec![operation],
            stashes: None,
        };
        write_history(&history_path, &history_after).required("write prepared recovery history");
        write_history_restore_journal(
            &journal_path,
            &HistoryRestoreJournal {
                version: HISTORY_RESTORE_JOURNAL_VERSION,
                direction: HistoryDirection::Undo,
                event_id: "event-prepared-recovery".to_owned(),
                history_path: history_path.to_string_lossy().into_owned(),
                snapshot_dir: root
                    .join(".sd/journal/undo/snapshots/event-prepared-recovery-before")
                    .to_string_lossy()
                    .into_owned(),
                phase: HistoryRestoreJournalPhase::Prepared,
                history_before: history_before.clone(),
                history_after: history_after.clone(),
            },
        )
        .required("write prepared recovery journal");

        let error = match crate::workspace_init::cli_workspace(root, "recover") {
            Ok(_) => panic!("prepared history restore must fail closed"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("history restore recovery conflict"));
        assert!(message.contains("payload completion was not durably recorded"));
        assert_eq!(
            read_history(&history_path).required("read unchanged prepared recovery history"),
            history_after
        );
        assert!(journal_path.exists());
    }

    #[test]
    fn workspace_context_recovers_redo_retention_on_startup() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open redo retention recovery workspace");
        let history_path = context.store.undo_history_path();
        let journal_path = crate::undo::redo_retention_journal_path(&history_path);
        let operation = UndoOperation {
            extra: BTreeMap::new(),
            event_id: "event-redo-recovery".to_owned(),
            command: "revert".to_owned(),
            argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
            worktree: "main".to_owned(),
            status: UndoStatus::Ok,
            recorded_at: "2026-09-20T00:00:00.000Z".to_owned(),
            before: UndoSnapshotRef {
                file: "before".to_owned(),
                rel: "before".to_owned(),
                state_hash: "before".to_owned(),
            },
            after: UndoSnapshotRef {
                file: "after".to_owned(),
                rel: "after".to_owned(),
                state_hash: "after".to_owned(),
            },
            worktree_extra: None,
            stash: None,
        };
        let history_before = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: Vec::new(),
            redo: vec![operation],
            stashes: None,
        };
        let history_after = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: Vec::new(),
            redo: Vec::new(),
            stashes: None,
        };
        let cleanup_root = context.store.undo_snapshot_root().join("stale-redo");
        fs::create_dir_all(&cleanup_root).required("create stale redo snapshot");
        fs::write(cleanup_root.join("payload"), b"stale").required("write stale redo snapshot");
        write_history(&history_path, &history_before).required("write redo recovery history");
        write_redo_retention_journal(
            &journal_path,
            &RedoRetentionJournal {
                version: REDO_RETENTION_JOURNAL_VERSION,
                history_path: history_path.to_string_lossy().into_owned(),
                phase: RedoRetentionJournalPhase::HistoryApplied,
                history_before,
                history_after: history_after.clone(),
                cleanup_roots: vec![cleanup_root.clone()],
            },
        )
        .required("write redo retention journal");

        workspace_context(root).required("recover redo retention on startup");

        assert_eq!(
            read_history(&history_path).required("read recovered redo history"),
            history_after
        );
        assert!(!journal_path.exists());
        assert!(!cleanup_root.exists());
    }

    #[test]
    fn redo_drift_restores_tracked_edits_without_deleting_them() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join(".git/info/exclude"), b".sd/\n")
            .required("ignore soda workspace in tracked edit undo redo test");
        let git = Repository::open(root).required("open tracked edit undo redo repository");
        let mut config = git.config().required("open tracked edit undo redo config");
        config
            .set_str("core.autocrlf", "false")
            .required("configure tracked edit undo redo autocrlf");
        let head = git
            .head()
            .required("read tracked edit undo redo HEAD")
            .target()
            .required("tracked edit undo redo HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find tracked edit undo redo HEAD")
            .tree()
            .required("read tracked edit undo redo tree")
            .get_path(Path::new("src/main.rs"))
            .required("read tracked edit undo redo path")
            .id()
            .to_string();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open tracked edit undo redo workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open tracked edit undo redo file");
        fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write tracked edit undo redo");

        assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        let history_path = context.store.undo_history_path();
        let event_id = read_history(&history_path)
            .required("read tracked edit undo redo history")
            .undo
            .last()
            .required("tracked edit undo redo event exists")
            .event_id
            .clone();

        assert_success(&render_at(root, ["undo", event_id.as_str()]), "undo");
        let pending_after_undo = context
            .store
            .read("verify pending after undo")
            .required("read pending after tracked edit undo");
        assert_eq!(
            pending_after_undo.changelists[DEFAULT_CHANGELIST].files[0].action,
            "edit"
        );
        let history_after_undo =
            read_history(&history_path).required("read history after tracked edit undo");
        let redo_operation = history_after_undo
            .redo
            .last()
            .required("read tracked edit redo operation");
        let undo_manifest = read_snapshot_manifest(Path::new(&redo_operation.before.file))
            .required("read tracked edit undo manifest");
        assert!(undo_manifest
            .worktree_files
            .iter()
            .any(|reference| reference.rel == "worktree/src/main.rs"));
        let redo_manifest = read_snapshot_manifest(Path::new(&redo_operation.after.file))
            .required("read tracked edit redo manifest");
        assert!(redo_manifest
            .worktree_files
            .iter()
            .any(|reference| reference.rel == "worktree/src/main.rs"));
        let prepared_pending = crate::prepare_pending_for_history_restore(
            &pending_after_undo,
            root,
            &[String::from("src/main.rs")],
            &[],
        );
        assert_eq!(
            prepared_pending.changelists[DEFAULT_CHANGELIST].files[0].action,
            "edit"
        );
        fs::write(root.join("src/other.rs"), b"drift\n").required("write tracked edit drift");

        assert_success(&render_at(root, ["redo", event_id.as_str()]), "redo");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read tracked edit after redo"),
            b"a\nb\nc\n"
        );
    }

    #[test]
    fn revert_submitted_edit_opens_inverse_edit_in_a_new_changelist() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submitted edit repository");
        fs::write(root.join("src/main.rs"), b"submitted change\n")
            .required("write submitted edit file");
        let mut index = git.index().required("read submitted edit index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage submitted edit");
        let tree_id = index.write_tree().required("write submitted edit tree");
        index.write().required("persist submitted edit index");
        let tree = git.find_tree(tree_id).required("find submitted edit tree");
        let parent_id = git
            .head()
            .required("read submitted edit parent")
            .target()
            .required("submitted edit parent has an object id");
        let parent = git
            .find_commit(parent_id)
            .required("find submitted edit parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create submitted edit signature");
        let commit = git
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "submitted edit",
                &tree,
                &[&parent],
            )
            .required("create submitted edit commit");

        let result = assert_success(
            &render_at(root, ["revert", commit.to_string().as_str()]),
            "revert",
        );
        assert_eq!(result["data"][0]["revertOf"], commit.to_string());
        assert_eq!(result["data"][0]["paths"][0], "src/main.rs");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read reverted submitted edit"),
            b"a\nb\nc\n"
        );
        let context =
            crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted edit");
        let state = context
            .store
            .read("verify")
            .required("read submitted edit pending state");
        let changelist = result["data"][0]["cl"]
            .as_str()
            .required("submitted edit result changelist");
        let opened = &state.changelists[changelist].files;
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].action, "edit");
        assert_eq!(
            opened[0].have_rev,
            git.blob(b"submitted change\n")
                .required("read submitted blob")
                .to_string()
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen reverted workspace")
            .store
            .read("verify")
            .required("read reverted pending state");
        assert!(persisted.changelists["default"].files.is_empty());
        assert!(!persisted.changelists.contains_key("feature"));
    }

    #[test]
    fn revert_submitted_add_opens_inverse_delete() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submitted add repository");
        fs::write(root.join("src/new.txt"), b"new file\n").required("write submitted add file");
        let mut index = git.index().required("read submitted add index");
        index
            .add_path(Path::new("src/new.txt"))
            .required("stage submitted add");
        index.write().required("persist submitted add index");
        let commit = repository.commit_current_index("submitted add");
        let target = git
            .find_commit(commit)
            .required("read submitted add commit");
        let parent = target.parent(0).required("read submitted add parent");
        assert_ne!(target.tree_id(), parent.tree_id());

        let result = assert_success(
            &render_at(root, ["revert", commit.to_string().as_str()]),
            "revert",
        );
        assert_eq!(result["data"][0]["revertOf"], commit.to_string());
        assert_eq!(result["data"][0]["paths"][0], "src/new.txt");
        assert!(!root.join("src/new.txt").exists());
        let context =
            crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted add");
        let state = context
            .store
            .read("verify")
            .required("read submitted add pending state");
        let changelist = result["data"][0]["cl"]
            .as_str()
            .required("submitted add result changelist");
        let opened = &state.changelists[changelist].files;
        assert_eq!(opened[0].action, "delete");
        assert_eq!(
            opened[0].have_rev,
            git.blob(b"new file\n")
                .required("read submitted add blob")
                .to_string()
        );
    }

    #[test]
    fn revert_submitted_delete_opens_inverse_add_with_parent_bytes() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submitted delete repository");
        fs::remove_file(root.join("src/main.rs")).required("remove submitted delete file");
        let mut index = git.index().required("read submitted delete index");
        index
            .remove_path(Path::new("src/main.rs"))
            .required("stage submitted delete");
        index.write().required("persist submitted delete index");
        let commit = repository.commit_current_index("submitted delete");
        let target = git
            .find_commit(commit)
            .required("read submitted delete commit");
        let parent = target.parent(0).required("read submitted delete parent");
        assert_ne!(target.tree_id(), parent.tree_id());

        let result = assert_success(
            &render_at(root, ["revert", commit.to_string().as_str()]),
            "revert",
        );
        assert_eq!(result["data"][0]["paths"][0], "src/main.rs");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read reverted submitted delete"),
            b"a\nb\nc\n"
        );
        let context = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen submitted delete");
        let state = context
            .store
            .read("verify")
            .required("read submitted delete pending state");
        let changelist = result["data"][0]["cl"]
            .as_str()
            .required("submitted delete result changelist");
        let opened = &state.changelists[changelist].files;
        assert_eq!(opened[0].action, "add");
        assert_eq!(opened[0].have_rev, "0");
    }

    #[test]
    fn revert_submitted_rejects_mode_changes_before_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        repository.commit_main_file_mode(0o100755, b"mode target\n");
        let git = Repository::open(root).required("open submitted mode repository");
        let target = git
            .head()
            .required("read submitted mode HEAD")
            .target()
            .required("submitted mode HEAD has a target");
        fs::write(root.join("src/main.rs"), b"mode target\n")
            .required("write submitted mode worktree");
        let before_context =
            crate::workspace_init::cli_workspace(root, "before").required("open submitted mode");
        let read_optional = |path: &Path, label: &str| match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => panic!("{label}: {error:?}"),
        };
        let pending_before = read_optional(
            &before_context.store.pending_path(),
            "read submitted mode pending",
        );
        let counter_before = read_optional(
            &before_context.store.counter_path(),
            "read submitted mode counter",
        );

        let result = assert_failed(
            &render_at(root, ["revert", target.to_string().as_str()]),
            "revert",
        );
        assert!(result["error"]
            .as_str()
            .required("submitted mode error")
            .contains("unsupported file mode"));
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read submitted mode worktree"),
            b"mode target\n"
        );
        let context =
            crate::workspace_init::cli_workspace(root, "verify").required("reopen submitted mode");
        assert_eq!(
            read_optional(
                &context.store.pending_path(),
                "read submitted mode pending after"
            ),
            pending_before,
        );
        assert_eq!(
            read_optional(
                &context.store.counter_path(),
                "read submitted mode counter after"
            ),
            counter_before,
        );
        let state = context
            .store
            .read("verify")
            .required("read submitted mode pending state");
        assert!(state.changelists["default"].files.is_empty());
        assert_eq!(state.changelists.len(), 1);
    }

    #[test]
    fn revert_submitted_rejects_mixed_typechange_before_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submitted typechange repository");
        fs::write(root.join("src/other.txt"), b"base\n").required("write typechange sibling");
        let mut index = git.index().required("read typechange setup index");
        index
            .add_path(Path::new("src/other.txt"))
            .required("stage typechange sibling");
        index.write().required("persist typechange setup index");
        repository.commit_current_index("typechange setup");

        fs::remove_file(root.join("src/main.rs")).required("remove typechange file");
        fs::create_dir(root.join("src/main.rs")).required("create typechange directory");
        fs::write(root.join("src/main.rs/child.txt"), b"child\n")
            .required("write typechange child");
        fs::write(root.join("src/other.txt"), b"changed sibling\n")
            .required("write typechange sibling worktree");
        let mut index = git.index().required("read mixed typechange index");
        index
            .remove_path(Path::new("src/main.rs"))
            .required("remove mixed typechange main entry");
        index
            .add_path(Path::new("src/main.rs/child.txt"))
            .required("stage mixed typechange child");
        index
            .add_path(Path::new("src/other.txt"))
            .required("stage mixed typechange sibling");
        index.write().required("persist mixed typechange index");
        let target = repository.commit_current_index("mixed typechange");
        fs::remove_dir_all(root.join("src/main.rs")).required("remove target typechange directory");
        let before_context = crate::workspace_init::cli_workspace(root, "before")
            .required("open mixed typechange workspace");
        let read_optional = |path: &Path, label: &str| match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => panic!("{label}: {error:?}"),
        };
        let pending_before = read_optional(
            &before_context.store.pending_path(),
            "read mixed typechange pending",
        );
        let counter_before = read_optional(
            &before_context.store.counter_path(),
            "read mixed typechange counter",
        );

        let result = assert_failed(
            &render_at(root, ["revert", target.to_string().as_str()]),
            "revert",
        );

        assert!(result["error"]
            .as_str()
            .required("mixed typechange error")
            .contains("unsupported file mode"));
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(
            fs::read(root.join("src/other.txt")).required("read mixed typechange sibling"),
            b"changed sibling\n"
        );
        let context = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen mixed typechange workspace");
        assert_eq!(
            read_optional(
                &context.store.pending_path(),
                "read mixed typechange pending after"
            ),
            pending_before,
        );
        assert_eq!(
            read_optional(
                &context.store.counter_path(),
                "read mixed typechange counter after"
            ),
            counter_before,
        );
        let state = context
            .store
            .read("verify")
            .required("read mixed typechange pending state");
        assert!(state.changelists["default"].files.is_empty());
        assert_eq!(state.changelists.len(), 1);
    }

    #[test]
    fn revert_submitted_rejects_invalid_target_shapes_before_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open submitted target repository");
        let initial = git
            .head()
            .required("read initial submitted target")
            .target()
            .required("initial submitted target has an object id");
        let initial_output = assert_failed(
            &render_at(root, ["revert", initial.to_string().as_str()]),
            "revert",
        );
        assert!(initial_output["error"]
            .as_str()
            .required("initial commit error")
            .contains("initial commit"));

        let empty = repository.commit_current_index("empty submitted change");
        let empty_output = assert_failed(
            &render_at(root, ["revert", empty.to_string().as_str()]),
            "revert",
        );
        assert!(empty_output["error"]
            .as_str()
            .required("empty commit error")
            .contains("no files to revert"));

        let tree = git
            .find_commit(empty)
            .required("find empty submitted commit")
            .tree_id();
        let non_commit_output = assert_failed(
            &render_at(root, ["revert", tree.to_string().as_str()]),
            "revert",
        );
        assert!(non_commit_output["error"]
            .as_str()
            .required("non-commit error")
            .contains("not a commit"));

        let unknown = "0123456789abcdef0123456789abcdef01234567";
        assert_failed(&render_at(root, ["revert", unknown]), "revert");

        assert_success(&render_at(root, ["change", "feature"]), "change");
        git.reference(
            "refs/heads/feature",
            initial,
            true,
            "create pending-name reference",
        )
        .required("create pending-name reference");
        let pending_output = assert_failed(&render_at(root, ["revert", "feature"]), "revert");
        assert!(pending_output["error"]
            .as_str()
            .required("pending change error")
            .contains("pending changelist"));
        let force_path_output = render_at(root, ["revert", "-f", "src/main.rs"]);
        assert_invalid(&force_path_output, "revert");
        assert!(json_output(&force_path_output)["error"]
            .as_str()
            .required("force path error")
            .contains("-f is only valid"));
    }

    #[test]
    fn revert_submitted_delete_restores_missing_parent_directories() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open nested submitted delete repository");
        let nested_path = root.join("src/nested/deeper.txt");
        fs::create_dir_all(
            nested_path
                .parent()
                .required("nested submitted delete parent"),
        )
        .required("create nested submitted delete directory");
        fs::write(&nested_path, b"nested file\n").required("write nested submitted delete file");
        let mut index = git
            .index()
            .required("read nested submitted delete add index");
        index
            .add_path(Path::new("src/nested/deeper.txt"))
            .required("stage nested submitted delete add");
        index
            .write()
            .required("persist nested submitted delete add index");
        repository.commit_current_index("submitted nested add");

        fs::remove_file(&nested_path).required("remove nested submitted delete file");
        fs::remove_dir_all(
            nested_path
                .parent()
                .required("nested submitted delete parent after remove"),
        )
        .required("remove nested submitted delete directory");
        let mut index = git.index().required("read nested submitted delete index");
        index
            .remove_path(Path::new("src/nested/deeper.txt"))
            .required("stage nested submitted delete");
        index
            .write()
            .required("persist nested submitted delete index");
        let commit = repository.commit_current_index("submitted nested delete");

        assert_success(
            &render_at(root, ["revert", commit.to_string().as_str()]),
            "revert",
        );
        assert_eq!(
            fs::read(&nested_path).required("read restored nested submitted delete"),
            b"nested file\n"
        );
    }

    #[test]
    fn revert_submitted_force_overwrites_later_head_change() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open force submitted repository");
        fs::write(root.join("src/main.rs"), b"target\n").required("write target submitted file");
        let mut index = git.index().required("read target submitted index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage target submitted file");
        index.write().required("persist target submitted index");
        let target = repository.commit_current_index("target submitted change");

        fs::write(root.join("src/main.rs"), b"later\n").required("write later submitted file");
        let mut index = git.index().required("read later submitted index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage later submitted file");
        index.write().required("persist later submitted index");
        repository.commit_current_index("later submitted change");

        let refused = assert_failed(
            &render_at(root, ["revert", target.to_string().as_str()]),
            "revert",
        );
        assert!(refused["error"]
            .as_str()
            .required("later head refusal")
            .contains("modified since change"));
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read later file after refusal"),
            b"later\n"
        );

        let result = assert_success(
            &render_at(root, ["revert", "-f", target.to_string().as_str()]),
            "revert",
        );
        assert_eq!(result["data"][0]["revertOf"], target.to_string());
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read forced reverted file"),
            b"a\nb\nc\n"
        );
    }

    #[test]
    fn revert_submitted_rejects_opened_staged_and_untracked_barriers() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open barrier submitted repository");
        fs::write(root.join("src/main.rs"), b"target\n").required("write barrier target file");
        let mut index = git.index().required("read barrier target index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage barrier target file");
        index.write().required("persist barrier target index");
        let target = repository.commit_current_index("barrier target change");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open barrier submitted workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: target.to_string(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open barrier submitted file");
        let opened = assert_failed(
            &render_at(root, ["revert", target.to_string().as_str()]),
            "revert",
        );
        assert!(opened["error"]
            .as_str()
            .required("opened barrier error")
            .contains("already opened"));

        let reopened = crate::workspace_init::cli_workspace(root, "reopen")
            .required("reopen barrier submitted workspace");
        sidecar::write_pending(
            &reopened.store.pending_path(),
            &default_pending_state("clear"),
        )
        .required("clear opened barrier");
        fs::write(root.join("src/main.rs"), b"staged\n").required("write staged barrier file");
        let mut index = git.index().required("read staged barrier index");
        index
            .add_path(Path::new("src/main.rs"))
            .required("stage staged barrier file");
        index.write().required("persist staged barrier index");
        let staged = assert_failed(
            &render_at(root, ["revert", target.to_string().as_str()]),
            "revert",
        );
        assert!(staged["error"]
            .as_str()
            .required("staged barrier error")
            .contains("staged changes"));

        let delete_repository = TestRepository::new();
        let delete_root = delete_repository.path.as_path();
        let delete_git =
            Repository::open(delete_root).required("open untracked collision repository");
        fs::remove_file(delete_root.join("src/main.rs"))
            .required("remove untracked collision target");
        let mut delete_index = delete_git
            .index()
            .required("read untracked collision index");
        delete_index
            .remove_path(Path::new("src/main.rs"))
            .required("stage untracked collision target");
        delete_index
            .write()
            .required("persist untracked collision index");
        let delete_target = delete_repository.commit_current_index("untracked collision target");
        fs::write(delete_root.join("src/main.rs"), b"untracked\n")
            .required("write untracked collision file");
        let collision = assert_failed(
            &render_at(delete_root, ["revert", delete_target.to_string().as_str()]),
            "revert",
        );
        assert!(collision["error"]
            .as_str()
            .required("untracked collision error")
            .contains("untracked"));
    }

    #[test]
    fn revert_all_can_scope_added_files_to_one_changelist() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert_success(&render_at(root, ["change", "other"]), "change");
        let feature_path = root.join("src/feature.txt");
        let other_path = root.join("src/other.txt");
        fs::write(&feature_path, b"feature\n").required("write feature file");
        fs::write(&other_path, b"other\n").required("write other file");

        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        for (changelist, path) in [("feature", "src/feature.txt"), ("other", "src/other.txt")] {
            context
                .store
                .open_file(
                    changelist,
                    OpenedFile {
                        workspace_path: path.to_owned(),
                        depot_path: format!("//depot/{path}"),
                        action: "add".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: "0".to_owned(),
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "seed",
                )
                .required("open added file");
        }

        let result = assert_success(
            &render_at(root, ["revert", "-a", "-c", "feature"]),
            "revert",
        );
        assert_eq!(result["data"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            fs::read(&feature_path)
                .expect_err("reverted scoped addition must be absent")
                .kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(
            fs::read(&other_path).required("read unrelated addition"),
            b"other\n"
        );

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen scoped revert workspace")
            .store
            .read("verify")
            .required("read scoped revert state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert_eq!(persisted.changelists["other"].files.len(), 1);
    }

    #[test]
    fn revert_all_can_scope_tracked_edits_to_one_changelist() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open scoped edit revert repository");
        let head = git
            .head()
            .required("read scoped edit revert HEAD")
            .target()
            .required("scoped edit revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find scoped edit revert HEAD")
            .tree()
            .required("read scoped edit revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read scoped edit revert path")
            .id()
            .to_string();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert_success(&render_at(root, ["change", "other"]), "change");

        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open scoped edit workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open scoped edit file");
        let added_path = root.join("src/other.txt");
        fs::write(&added_path, b"other\n").required("write scoped added file");
        context
            .store
            .open_file(
                "other",
                OpenedFile {
                    workspace_path: "src/other.txt".to_owned(),
                    depot_path: "//depot/src/other.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open scoped added file");
        fs::write(root.join("src/main.rs"), b"scoped\n").required("write scoped edit");

        let result = assert_success(
            &render_at(root, ["revert", "-a", "-c", "feature"]),
            "revert",
        );
        assert_eq!(result["data"][0]["was"], "edit");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read scoped restored edit"),
            b"a\nb\nc\n"
        );
        assert!(added_path.exists());

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen scoped edit workspace")
            .store
            .read("verify")
            .required("read scoped edit state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert_eq!(persisted.changelists["other"].files.len(), 1);
    }

    #[test]
    fn revert_all_can_scope_tracked_deletes_to_one_changelist() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open scoped delete revert repository");
        let head = git
            .head()
            .required("read scoped delete revert HEAD")
            .target()
            .required("scoped delete revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find scoped delete revert HEAD")
            .tree()
            .required("read scoped delete revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read scoped delete revert path")
            .id()
            .to_string();
        assert_success(&render_at(root, ["change", "feature"]), "change");
        assert_success(&render_at(root, ["change", "other"]), "change");

        let other_path = root.join("src/other.txt");
        fs::write(&other_path, b"other\n").required("write scoped delete sibling");
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open scoped delete workspace");
        context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open scoped delete file");
        context
            .store
            .open_file(
                "other",
                OpenedFile {
                    workspace_path: "src/other.txt".to_owned(),
                    depot_path: "//depot/src/other.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open scoped delete sibling");
        fs::remove_file(root.join("src/main.rs")).required("remove scoped delete file");

        let result = assert_success(
            &render_at(root, ["revert", "-a", "-c", "feature"]),
            "revert",
        );
        assert_eq!(result["data"][0]["was"], "delete");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read scoped restored delete"),
            b"a\nb\nc\n"
        );
        assert!(other_path.exists());

        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen scoped delete workspace")
            .store
            .read("verify")
            .required("read scoped delete state");
        assert!(!persisted.changelists.contains_key("feature"));
        assert_eq!(persisted.changelists["other"].files.len(), 1);
    }

    #[test]
    fn revert_tracked_edit_restores_recorded_baseline_and_clears_pending() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open tracked edit revert repository");
        let head = git
            .head()
            .required("read tracked edit revert HEAD")
            .target()
            .required("tracked edit revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find tracked edit revert HEAD")
            .tree()
            .required("read tracked edit revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read tracked edit revert path")
            .id()
            .to_string();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open tracked edit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open tracked edit file");
        fs::write(root.join("src/main.rs"), b"a\nB\nc\n").required("write tracked edit");

        let result = assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert_eq!(
            result["data"],
            json!([{
                "path": "src/main.rs",
                "action": "reverted",
                "cl": DEFAULT_CHANGELIST,
                "was": "edit",
            }])
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read restored tracked edit"),
            b"a\nb\nc\n"
        );
        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen tracked edit workspace")
            .store
            .read("verify")
            .required("read restored tracked edit state");
        assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
    }

    #[test]
    fn revert_tracked_edit_restores_checkout_form_bytes() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open checkout-form revert repository");
        let mut config = git.config().required("open checkout-form revert config");
        config
            .set_str("core.autocrlf", "true")
            .required("configure checkout-form revert autocrlf");
        let head = git
            .head()
            .required("read checkout-form revert HEAD")
            .target()
            .required("checkout-form revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find checkout-form revert HEAD")
            .tree()
            .required("read checkout-form revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read checkout-form revert path")
            .id()
            .to_string();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open checkout-form revert workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open checkout-form revert file");
        fs::write(root.join("src/main.rs"), b"a\r\nB\r\nc\r\n")
            .required("write checkout-form edit");

        assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read checkout-form restore"),
            b"a\r\nb\r\nc\r\n"
        );
    }

    #[test]
    fn revert_tracked_delete_restores_checkout_form_bytes() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open checkout-form delete repository");
        let mut config = git.config().required("open checkout-form delete config");
        config
            .set_str("core.autocrlf", "true")
            .required("configure checkout-form delete autocrlf");
        let head = git
            .head()
            .required("read checkout-form delete HEAD")
            .target()
            .required("checkout-form delete HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find checkout-form delete HEAD")
            .tree()
            .required("read checkout-form delete tree")
            .get_path(Path::new("src/main.rs"))
            .required("read checkout-form delete path")
            .id()
            .to_string();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open checkout-form delete workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open checkout-form delete file");
        fs::remove_file(root.join("src/main.rs")).required("remove checkout-form delete");

        assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read checkout-form delete restore"),
            b"a\r\nb\r\nc\r\n"
        );
    }

    #[test]
    fn revert_tracked_delete_restores_recorded_baseline_and_clears_pending() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open tracked delete revert repository");
        let head = git
            .head()
            .required("read tracked delete revert HEAD")
            .target()
            .required("tracked delete revert HEAD has a target");
        let have_rev = git
            .find_commit(head)
            .required("find tracked delete revert HEAD")
            .tree()
            .required("read tracked delete revert tree")
            .get_path(Path::new("src/main.rs"))
            .required("read tracked delete revert path")
            .id()
            .to_string();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open tracked delete workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open tracked delete file");
        fs::remove_file(root.join("src/main.rs")).required("remove tracked delete file");

        let result = assert_success(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert_eq!(
            result["data"],
            json!([{
                "path": "src/main.rs",
                "action": "reverted",
                "cl": DEFAULT_CHANGELIST,
                "was": "delete",
            }])
        );
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read restored tracked delete"),
            b"a\nb\nc\n"
        );
        let persisted = crate::workspace_init::cli_workspace(root, "verify")
            .required("reopen tracked delete workspace")
            .store
            .read("verify")
            .required("read restored tracked delete state");
        assert!(persisted.changelists[DEFAULT_CHANGELIST].files.is_empty());
    }

    #[test]
    fn revert_rejects_tracked_delete_for_executable_and_symlink_modes() {
        for (mode, contents, label) in [
            (0o100755, b"a\nb\nc\n".as_slice(), "Executable"),
            (0o120000, b"src/main.rs".as_slice(), "Symlink"),
        ] {
            let repository = TestRepository::new();
            let root = repository.path.as_path();
            let have_rev = repository.commit_main_file_mode(mode, contents);
            let context = crate::workspace_init::cli_workspace(root, "seed")
                .required("open unsupported mode workspace");
            context
                .store
                .open_file(
                    DEFAULT_CHANGELIST,
                    OpenedFile {
                        workspace_path: "src/main.rs".to_owned(),
                        depot_path: "//depot/src/main.rs".to_owned(),
                        action: "delete".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev,
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "seed",
                )
                .required("open unsupported mode file");
            fs::remove_file(root.join("src/main.rs")).required("remove unsupported mode file");
            let before = fs::read(context.store.pending_path())
                .required("read unsupported mode pending before refusal");

            let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
            assert!(output["error"]
                .as_str()
                .required("unsupported mode error")
                .contains(&format!("recorded Git file mode {label} is unsupported")));
            assert!(!root.join("src/main.rs").exists());
            assert_eq!(
                fs::read(context.store.pending_path())
                    .required("read unsupported mode pending after refusal"),
                before
            );
        }
    }

    #[test]
    fn revert_rolls_back_workspace_mutation_when_pending_persistence_fails() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open rollback repository");
        fs::write(root.join("src/locked.txt"), b"locked\n").required("write rollback sibling");
        let mut index = git.index().required("read rollback index");
        index
            .add_path(Path::new("src/locked.txt"))
            .required("stage rollback sibling");
        let tree_id = index.write_tree().required("write rollback tree");
        index.write().required("persist rollback index");
        let tree = git.find_tree(tree_id).required("find rollback tree");
        let head = git
            .head()
            .required("read rollback HEAD")
            .target()
            .required("rollback HEAD has a target");
        let parent = git.find_commit(head).required("find rollback parent");
        let signature = Signature::now("Soda Test", "soda-test@example.invalid")
            .required("create rollback signature");
        git.commit(
            Some("HEAD"),
            &signature,
            &signature,
            "rollback sibling commit",
            &tree,
            &[&parent],
        )
        .required("create rollback sibling commit");
        let head = git
            .head()
            .required("read rollback updated HEAD")
            .target()
            .required("rollback updated HEAD has a target");
        let tree = git
            .find_commit(head)
            .required("find rollback updated HEAD")
            .tree()
            .required("read rollback updated tree");
        let main_rev = tree
            .get_path(Path::new("src/main.rs"))
            .required("read rollback main path")
            .id()
            .to_string();
        let locked_rev = tree
            .get_path(Path::new("src/locked.txt"))
            .required("read rollback locked path")
            .id()
            .to_string();
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open rollback workspace");
        for (path, have_rev) in [("src/main.rs", main_rev), ("src/locked.txt", locked_rev)] {
            context
                .store
                .open_file(
                    DEFAULT_CHANGELIST,
                    OpenedFile {
                        workspace_path: path.to_owned(),
                        depot_path: format!("//depot/{path}"),
                        action: "delete".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev,
                        opened_at: "seed".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "seed",
                )
                .required("open rollback file");
        }
        fs::remove_file(root.join("src/main.rs")).required("remove rollback first file");
        let before_pending =
            fs::read(context.store.pending_path()).required("read rollback pending before");
        let error = context
            .store
            .revert_opened_files_with_pending_writer(
                root,
                &["src/main.rs".to_owned(), "src/locked.txt".to_owned()],
                None,
                false,
                "revert",
                |path, _| {
                    Err(crate::sidecar::SidecarError::Write {
                        path: path.to_path_buf(),
                        source: Box::new(io::Error::new(
                            ErrorKind::PermissionDenied,
                            "injected pending write failure",
                        )),
                    })
                },
            )
            .required_err("rollback revert should fail");
        assert!(error.to_string().contains("could not write sidecar"));
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(
            fs::read(root.join("src/locked.txt")).required("read rollback sibling"),
            b"locked\n"
        );
        assert_eq!(
            fs::read(context.store.pending_path()).required("read rollback pending after"),
            before_pending
        );
    }

    #[test]
    fn revert_rejects_unsupported_files_and_mixed_all_arguments_without_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context =
            crate::workspace_init::cli_workspace(root, "seed").required("open test workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "branch".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "1".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open edited file");
        let before = fs::read(context.store.pending_path()).required("read pending before refusal");

        let unsupported = render_at(root, ["revert", "src/main.rs"]);
        assert_failed(&unsupported, "revert");
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending after refusal"),
            before
        );
        assert!(root.join("src/main.rs").exists());

        let mixed = render_at(root, ["revert", "-a", "src/main.rs"]);
        assert_invalid(&mixed, "revert");
        assert_eq!(
            fs::read(context.store.pending_path()).required("read pending after mixed refusal"),
            before
        );
    }

    #[test]
    fn revert_rejects_invalid_tracked_delete_revision_without_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open invalid delete workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "not-a-blob".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open invalid delete file");
        fs::remove_file(root.join("src/main.rs")).required("remove invalid delete file");
        let before = fs::read(context.store.pending_path()).required("read invalid delete pending");

        let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert!(output["error"]
            .as_str()
            .required("invalid delete revision error")
            .contains("invalid recorded revision"));
        assert!(!root.join("src/main.rs").exists());
        assert_eq!(
            fs::read(context.store.pending_path())
                .required("read invalid delete pending after refusal"),
            before
        );
    }

    #[test]
    fn revert_rejects_invalid_tracked_edit_revision_without_mutation() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open invalid edit workspace");
        context
            .store
            .open_file(
                DEFAULT_CHANGELIST,
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "not-a-blob".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open invalid edit file");
        fs::write(root.join("src/main.rs"), b"dirty\n").required("write invalid edit");
        let before = fs::read(context.store.pending_path()).required("read invalid edit pending");

        let output = assert_failed(&render_at(root, ["revert", "src/main.rs"]), "revert");
        assert!(output["error"]
            .as_str()
            .required("invalid edit revision error")
            .contains("invalid recorded revision"));
        assert_eq!(
            fs::read(root.join("src/main.rs")).required("read invalid edit after refusal"),
            b"dirty\n"
        );
        assert_eq!(
            fs::read(context.store.pending_path())
                .required("read invalid edit pending after refusal"),
            before
        );
    }

    #[test]
    fn workspace_command_rejects_invalid_arguments_and_lists_help() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_invalid(&render_at(root, ["change"]), "change");
        assert_invalid(&render_at(root, ["assign", "src/main.rs"]), "assign");
        assert_invalid(
            &render_at(root, ["chunk", "-c", "feature", "src/main.rs"]),
            "chunk",
        );
        assert_invalid(&render_at(root, ["chunks", "a", "b"]), "chunks");
        assert_invalid(&render_at(root, ["opened", "--all"]), "opened");
        assert_invalid(&render_at(root, ["abort", "extra"]), "abort");
        assert_invalid(&render_at(root, ["continue", "extra"]), "continue");

        let help = render_at(root, ["-h"]);
        assert_eq!(help.exit_code, SUCCESS_EXIT_CODE);
        for command in [
            "abort",
            "change",
            "continue",
            "assign",
            "chunk",
            "chunks",
            "conflicts",
            "diff",
            "files",
            "history",
            "opened",
        ] {
            assert!(help.stdout.contains(command), "missing {command} help");
        }
        assert!(help.stdout.contains("assign [options] <files...>"));
        assert!(help.stdout.contains("chunk [options] <spec>"));
    }

    #[test]
    fn runtime_journal_writes_one_begin_end_pair_for_a_workspace_command() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        cli_workspace(root, "runtime-journal-seed")
            .required("initialize runtime journal workspace");

        let output = assert_success(&render_at(root, ["status"]), "status");
        assert!(output["data"].is_object());

        let records = crate::journal::read_records(
            crate::workspace_paths::WorkspacePaths::from_repo_root(root).journal_dir(),
            isize::MAX,
        )
        .records;
        let begin_id = records
            .iter()
            .find_map(|record| match record {
                JournalRecord::Begin {
                    command, event_id, ..
                } if command == "status" => Some(event_id.clone()),
                _ => None,
            })
            .required("status begin event");
        let end_id = records
            .iter()
            .find_map(|record| match record {
                JournalRecord::End { event_id, .. } if event_id == &begin_id => {
                    Some(event_id.clone())
                }
                _ => None,
            })
            .required("status end event");
        assert_eq!(
            records
                .iter()
                .filter(|record| matches!(
                    record,
                    JournalRecord::Begin { command, .. } if command == "status"
                ))
                .count(),
            1
        );
        assert_eq!(
            records
                .iter()
                .filter(|record| matches!(
                    record,
                    JournalRecord::End { event_id, .. } if event_id == &begin_id
                ))
                .count(),
            1
        );
        assert_eq!(begin_id, end_id);
    }

    #[test]
    fn quality_journal_since_accepts_runtime_timestamp() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open runtime journal timestamp workspace");
        fs::create_dir_all(context.store.journal_dir())
            .required("create runtime journal timestamp directory");

        let begin = json!({
            "type": "begin",
            "v": 1,
            "eventId": "runtime-event",
            "ts": 1700000000000_u64,
            "command": "status",
            "argv": ["status"],
            "cwd": root.to_string_lossy(),
            "worktree": null,
            "pid": 101
        });
        let end = json!({
            "type": "end",
            "v": 1,
            "eventId": "runtime-event",
            "ts": 1700000001000_u64,
            "status": "ok",
            "exitCode": 0,
            "durationMs": 1000
        });
        let segment = context.store.journal_dir().join("0000000001.ndjson");
        fs::write(
            segment,
            format!(
                "{}\n{}\n",
                serde_json::to_string(&begin).unwrap(),
                serde_json::to_string(&end).unwrap()
            ),
        )
        .required("write runtime journal timestamp records");

        let output = assert_success(
            &render_at(
                root,
                ["journal", "-s", "2023-11-14T00:00:00.000Z", "-c", "status"],
            ),
            "journal",
        );

        assert_eq!(output["data"]["count"], 1);
        assert_eq!(output["data"]["operations"][0]["eventId"], "runtime-event");
    }

    #[test]
    fn journal_command_lists_details_and_undo_redo_filters() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let context = crate::workspace_init::cli_workspace(root, "seed")
            .required("open journal command workspace");
        let journal_dir = context.store.journal_dir();
        let worktree = context.worktree.clone();

        let ok_event = "journal-event-ok";
        let error_event = "journal-event-error";
        let append = |record| {
            let outcome = append_record(&journal_dir, &record, Default::default());
            assert!(outcome.persisted, "journal record was not persisted");
        };
        append(JournalRecord::Begin {
            v: 1,
            event_id: ok_event.to_owned(),
            ts: "2026-01-02T03:04:05.000Z".to_owned(),
            command: "revert".to_owned(),
            argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
            cwd: root.to_string_lossy().into_owned(),
            worktree: Some(worktree.clone()),
            pid: 101,
            sd_version: Some("0.1.0".to_owned()),
            recovery: Some(RecoveryMetadata {
                attempted: Some(false),
                reason: None,
                extra: BTreeMap::new(),
            }),
            undo: Some(UndoMetadata {
                snapshot_id: Some("snapshot-ok".to_owned()),
                available: None,
                eligible: Some(true),
                reason: None,
                extra: BTreeMap::new(),
            }),
        });
        append(JournalRecord::End {
            v: 1,
            event_id: ok_event.to_owned(),
            ts: "2026-01-02T03:04:06.000Z".to_owned(),
            status: JournalStatus::Ok,
            exit_code: Some(0),
            duration_ms: 1000,
            error_message: None,
            error: None,
            output_preview: Some(
                r#"{"detail":{"path":"src/main.rs","action":"reverted"}}"#.to_owned(),
            ),
            recovery: None,
            lifecycle_hooks: Some(LifecycleHooks::from([JournalLifecycleHook {
                hook: "post-merge".to_owned(),
                ran: true,
                exit_code: 0,
                duration_ms: 3,
                skipped: None,
                protocol_version: Some(1),
                executor: Some("approvedHost".to_owned()),
                executor_version: Some("1".to_owned()),
                hook_digest: Some("sha256:test".to_owned()),
                invocation_id: Some("invocation-journal".to_owned()),
                phase: Some("lifecycle".to_owned()),
                completion: Some("success".to_owned()),
                output_preview: Some("ok".to_owned()),
                warning: None,
                error: None,
                extra: BTreeMap::new(),
            }])),
            undo: None,
        });
        append(JournalRecord::Begin {
            v: 1,
            event_id: error_event.to_owned(),
            ts: "2026-01-02T04:04:05.000Z".to_owned(),
            command: "submit".to_owned(),
            argv: vec!["submit".to_owned()],
            cwd: root.to_string_lossy().into_owned(),
            worktree: Some(worktree),
            pid: 102,
            sd_version: None,
            recovery: None,
            undo: Some(UndoMetadata {
                snapshot_id: None,
                available: None,
                eligible: Some(false),
                reason: Some("submit failed".to_owned()),
                extra: BTreeMap::new(),
            }),
        });
        append(JournalRecord::End {
            v: 1,
            event_id: error_event.to_owned(),
            ts: "2026-01-02T04:04:06.000Z".to_owned(),
            status: JournalStatus::Error,
            exit_code: Some(1),
            duration_ms: 1000,
            error_message: Some("submit failed".to_owned()),
            error: Some(ErrorMetadata {
                name: Some("SubmitError".to_owned()),
                message: Some("submit failed".to_owned()),
                stack: None,
                code: Some("SUBMIT_FAILED".to_owned()),
                extra: BTreeMap::new(),
            }),
            output_preview: None,
            recovery: None,
            lifecycle_hooks: None,
            undo: None,
        });

        let history = UndoHistory {
            extra: BTreeMap::new(),
            version: UNDO_VERSION,
            undo: vec![UndoOperation {
                extra: BTreeMap::new(),
                event_id: ok_event.to_owned(),
                command: "revert".to_owned(),
                argv: vec!["revert".to_owned(), "src/main.rs".to_owned()],
                worktree: "main".to_owned(),
                status: UndoStatus::Ok,
                recorded_at: "2026-01-02T03:04:06.000Z".to_owned(),
                before: UndoSnapshotRef {
                    file: "before".to_owned(),
                    rel: "before".to_owned(),
                    state_hash: "before".to_owned(),
                },
                after: UndoSnapshotRef {
                    file: "after".to_owned(),
                    rel: "after".to_owned(),
                    state_hash: "after".to_owned(),
                },
                worktree_extra: None,
                stash: None,
            }],
            redo: vec![UndoOperation {
                extra: BTreeMap::new(),
                event_id: error_event.to_owned(),
                command: "submit".to_owned(),
                argv: vec!["submit".to_owned()],
                worktree: "main".to_owned(),
                status: UndoStatus::Error,
                recorded_at: "2026-01-02T04:04:06.000Z".to_owned(),
                before: UndoSnapshotRef {
                    file: "before-redo".to_owned(),
                    rel: "before-redo".to_owned(),
                    state_hash: "before-redo".to_owned(),
                },
                after: UndoSnapshotRef {
                    file: "after-redo".to_owned(),
                    rel: "after-redo".to_owned(),
                    state_hash: "after-redo".to_owned(),
                },
                worktree_extra: None,
                stash: None,
            }],
            stashes: None,
        };
        write_history(context.store.undo_history_path(), &history)
            .required("write journal command history");

        let list = assert_success(&render_at(root, ["journal", "-m", "2"]), "journal");
        assert_eq!(list["data"]["count"], 2);
        assert_eq!(
            list["data"]["operations"]
                .as_array()
                .required("journal list operations")
                .len(),
            2
        );
        assert_eq!(list["data"]["operations"][0]["eventId"], error_event);
        assert_eq!(list["data"]["operations"][0]["status"], "error");
        assert_eq!(list["data"]["operations"][0]["redoable"], true);
        assert_eq!(list["data"]["operations"][0]["undoReason"], "submit failed");
        assert_eq!(list["data"]["operations"][1]["eventId"], ok_event);
        assert_eq!(
            list["data"]["operations"][1]["output"]["detail"]["action"],
            "reverted"
        );
        assert_eq!(list["data"]["operations"][1]["undoable"], true);
        assert_eq!(
            list["data"]["operations"][1]["lifecycleHooks"][0]["hook"],
            "post-merge"
        );
        assert_eq!(
            list["data"]["operations"][1]["lifecycleHooks"][0]["completion"],
            "success"
        );

        let detail = assert_success(&render_at(root, ["journal", ok_event]), "journal");
        assert_eq!(detail["data"]["eventId"], ok_event);
        assert_eq!(
            detail["data"]["operation"]["startedAt"],
            "2026-01-02T03:04:05.000Z"
        );
        assert_eq!(
            detail["data"]["operation"]["endedAt"],
            "2026-01-02T03:04:06.000Z"
        );
        assert_eq!(detail["data"]["operation"]["exitCode"], 0);
        assert_eq!(detail["data"]["operation"]["durationMs"], 1000);

        let missing = assert_success(
            &render_at(root, ["journal", "journal-event-missing"]),
            "journal",
        );
        assert_eq!(missing["data"]["eventId"], "journal-event-missing");
        assert!(missing["data"]["operation"].is_null());

        let detail_ignores_filters = assert_success(
            &render_at(
                root,
                [
                    "journal",
                    ok_event,
                    "-m",
                    "0",
                    "-s",
                    "2026-12-31T00:00:00.000Z",
                    "-c",
                    "submit",
                    "-t",
                    "error",
                ],
            ),
            "journal",
        );
        assert_eq!(detail_ignores_filters["data"]["eventId"], ok_event);
        assert_eq!(
            detail_ignores_filters["data"]["operation"]["eventId"],
            ok_event
        );

        let undoable = assert_success(&render_at(root, ["journal", "undoable"]), "journal");
        assert_eq!(undoable["data"]["count"], 1);
        assert_eq!(
            undoable["data"]["operations"]
                .as_array()
                .required("journal undoable operations")
                .len(),
            1
        );
        assert_eq!(undoable["data"]["operations"][0]["eventId"], ok_event);

        let redoable = assert_success(&render_at(root, ["journal", "redoable"]), "journal");
        assert_eq!(redoable["data"]["count"], 1);
        assert_eq!(
            redoable["data"]["operations"]
                .as_array()
                .required("journal redoable operations")
                .len(),
            1
        );
        assert_eq!(redoable["data"]["operations"][0]["eventId"], error_event);

        let filtered = assert_success(
            &render_at(
                root,
                [
                    "journal",
                    "-s",
                    "2026-01-02T03:30:00.000Z",
                    "-c",
                    "submit",
                    "-t",
                    "error",
                ],
            ),
            "journal",
        );
        assert_eq!(filtered["data"]["count"], 1);
        assert_eq!(
            filtered["data"]["operations"]
                .as_array()
                .required("journal filter operations")
                .len(),
            1
        );
        assert_eq!(filtered["data"]["operations"][0]["eventId"], error_event);

        let timezone_filtered = assert_success(
            &render_at(root, ["journal", "-s", "2026-01-02T00:00:00.000-05:00"]),
            "journal",
        );
        assert_eq!(timezone_filtered["data"]["count"], 0);

        let zero_limit = assert_success(&render_at(root, ["journal", "-m", "0"]), "journal");
        assert_eq!(zero_limit["data"]["count"], 0);
        assert_eq!(
            zero_limit["data"]["operations"]
                .as_array()
                .required("journal zero-limit operations")
                .len(),
            0
        );
    }

    #[test]
    fn dpk_pack_materialize_apply_command_round_trip() {
        let source_repository = TestRepository::new();
        let source_root = source_repository.path.as_path();
        let destination_repository = TestRepository::new();
        let destination_root = destination_repository.path.as_path();
        let source_git = Repository::open(source_root).required("open DPK source repository");
        let have_rev = source_git
            .head()
            .required("read DPK source HEAD")
            .target()
            .required("DPK source HEAD has a target")
            .to_string();
        let changed_text = b"feature text\n";
        let binary_bytes = [0_u8, 255, 1];

        assert_success(&render_at(source_root, ["change", "feature"]), "change");
        assert_success(&render_at(destination_root, ["change", "target"]), "change");

        let source_context =
            crate::workspace_init::cli_workspace(source_root, "seed").required("open DPK source");
        source_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open DPK source text file");
        fs::write(source_root.join("src/main.rs"), changed_text).required("write DPK source text");

        let binary_path = source_root.join("assets/blob.bin");
        fs::create_dir_all(
            binary_path
                .parent()
                .required("DPK source binary parent directory"),
        )
        .required("create DPK source binary directory");
        fs::write(&binary_path, binary_bytes).required("write DPK source binary");
        source_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "assets/blob.bin".to_owned(),
                    depot_path: "//depot/assets/blob.bin".to_owned(),
                    action: "add".to_owned(),
                    file_type: "binary".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open DPK source binary file");

        let text_materialized = assert_success(
            &render_at(source_root, ["materialize", "src/main.rs", "-c", "feature"]),
            "materialize",
        );
        assert_eq!(text_materialized["data"][0]["schemaVersion"], 2);
        assert_eq!(text_materialized["data"][0]["type"], "text");
        assert_eq!(text_materialized["data"][0]["binary"], false);
        assert_eq!(text_materialized["data"][0]["base"], "a\nb\nc\n");
        assert_eq!(text_materialized["data"][0]["post"], "feature text\n");
        assert_eq!(text_materialized["data"][0]["baseSize"], 6);
        assert_eq!(text_materialized["data"][0]["postSize"], changed_text.len());
        assert!(text_materialized["data"][0]["baseSha"].as_str().is_some());
        assert!(text_materialized["data"][0]["postSha"].as_str().is_some());

        let binary_materialized = assert_success(
            &render_at(
                source_root,
                ["materialize", "assets/blob.bin", "-c", "feature"],
            ),
            "materialize",
        );
        assert_eq!(binary_materialized["data"][0]["schemaVersion"], 2);
        assert_eq!(binary_materialized["data"][0]["type"], "binary");
        assert_eq!(binary_materialized["data"][0]["binary"], true);
        assert_eq!(binary_materialized["data"][0]["base"], Value::Null);
        assert_eq!(binary_materialized["data"][0]["post"], Value::Null);
        assert_eq!(binary_materialized["data"][0]["postSize"], 3);
        assert!(binary_materialized["data"][0]["postSha"].as_str().is_some());

        let artifact_path = source_root.join("artifact.dpk");
        let artifact_arg = artifact_path.to_string_lossy().into_owned();
        assert_success(
            &render_at(
                source_root,
                ["pack", "feature", "-o", artifact_arg.as_str()],
            ),
            "pack",
        );
        let packed = read_archive(&artifact_path).required("read packed DPK archive");
        assert!(packed.manifest.datime > 0);
        assert!(packed.manifest.provenance.contains_key("sourceRepoRoot"));
        assert!(packed.manifest.provenance.contains_key("sourceWorktree"));
        assert!(packed.manifest.provenance.contains_key("sourceHead"));
        assert!(packed.manifest.provenance.contains_key("sourceRef"));
        assert!(!packed.manifest.provenance.contains_key("SourceRepoRoot"));
        let destination_artifact = destination_root.join("artifact.dpk");
        fs::copy(&artifact_path, &destination_artifact).required("copy DPK artifact");

        let destination_text_path = destination_root.join("src/main.rs");
        let destination_binary_path = destination_root.join("assets/blob.bin");
        let destination_text_before =
            fs::read(&destination_text_path).required("read destination text before dry-run");
        let destination_binary_before = fs::read(&destination_binary_path).ok();
        let dry_run = assert_success(
            &render_at(
                destination_root,
                ["apply", "artifact.dpk", "-n", "-c", "target"],
            ),
            "apply",
        );
        assert_eq!(dry_run["data"][0]["dryRun"], true);
        assert_eq!(dry_run["data"][0]["fileCount"], 2);
        assert_eq!(
            dry_run["data"][0]["paths"],
            json!(["assets/blob.bin", "src/main.rs"])
        );
        assert_eq!(
            fs::read(&destination_text_path).required("read destination text after dry-run"),
            destination_text_before
        );
        assert_eq!(
            fs::read(&destination_binary_path).ok(),
            destination_binary_before
        );

        let applied = assert_success(
            &render_at(destination_root, ["apply", "artifact.dpk", "-c", "target"]),
            "apply",
        );
        assert_eq!(applied["data"][0]["fileCount"], 2);
        assert_eq!(
            applied["data"][0]["paths"],
            json!(["assets/blob.bin", "src/main.rs"])
        );
        assert_eq!(
            fs::read(&destination_text_path).required("read applied destination text"),
            changed_text
        );
        assert_eq!(
            fs::read(&destination_binary_path).required("read applied destination binary"),
            binary_bytes
        );

        let opened = assert_success(
            &render_at(destination_root, ["opened", "-c", "target"]),
            "opened",
        );
        assert_eq!(
            opened["data"]["changelists"][0]["files"],
            json!([
                {
                    "path": "assets/blob.bin",
                    "cl": "target",
                    "rev": "1",
                    "action": "add",
                    "type": "binary",
                },
                {
                    "path": "src/main.rs",
                    "cl": "target",
                    "rev": "head",
                    "action": "edit",
                    "type": "text",
                },
            ])
        );
    }

    #[test]
    fn dpk_pack_from_diff_bundle_round_trip() {
        let source_repository = TestRepository::new();
        let source_root = source_repository.path.as_path();
        let destination_repository = TestRepository::new();
        let destination_root = destination_repository.path.as_path();
        let changed = b"from diff bundle\n";

        fs::write(source_root.join("src/main.rs"), changed).required("write source diff change");
        let diff = assert_success(&render_at(source_root, ["diff"]), "diff");
        let bundle_path = source_root.join("bundle.json");
        fs::write(
            &bundle_path,
            serde_json::to_vec(&diff["data"]).required("serialize diff bundle"),
        )
        .required("write diff bundle");

        let artifact_path = source_root.join("from-diff.dpk");
        let artifact_arg = artifact_path.to_string_lossy().into_owned();
        assert_success(
            &render_at(
                source_root,
                ["pack", "-p", "bundle.json", "-o", artifact_arg.as_str()],
            ),
            "pack",
        );
        let packed = read_archive(&artifact_path).required("read from-diff DPK archive");
        assert_eq!(packed.manifest.version, 6);
        assert_eq!(packed.manifest.records.len(), 1);
        assert!(packed.manifest.provenance.contains_key("sourceRepoRoot"));
        assert!(packed.manifest.provenance.contains_key("sourceWorktree"));
        assert!(packed.manifest.provenance.contains_key("sourceHead"));
        assert!(packed.manifest.provenance.contains_key("sourceRef"));
        let record = &packed.manifest.records[0];
        assert_eq!(record.action, DpkAction::Edit);
        assert_eq!(record.file_type, DpkFileType::Text);
        assert_eq!(record.ocd, "oc_");
        assert_eq!(record.depot_path, "//depot/src/main.rs");
        assert_eq!(record.base_rev, 1);
        assert_eq!(record.mapped_path, "//depot/src/main.rs");
        assert_eq!(record.orig, Some(b"a\nb\nc\n".to_vec()));
        assert_eq!(record.changed, Some(changed.to_vec()));

        assert_success(&render_at(destination_root, ["change", "target"]), "change");
        fs::copy(&artifact_path, destination_root.join("from-diff.dpk"))
            .required("copy from-diff DPK archive");
        assert_success(
            &render_at(destination_root, ["apply", "from-diff.dpk", "-c", "target"]),
            "apply",
        );
        assert_eq!(
            fs::read(destination_root.join("src/main.rs")).required("read applied from-diff file"),
            changed
        );
    }

    #[test]
    fn dpk_pack_accepts_executable_tracked_edit_without_mode_metadata() {
        let source_repository = TestRepository::new();
        source_repository.commit_main_file_mode(0o100755, b"a\nb\nc\n");
        let source_root = source_repository.path.as_path();
        let destination_repository = TestRepository::new();
        destination_repository.commit_main_file_mode(0o100755, b"a\nb\nc\n");
        let destination_root = destination_repository.path.as_path();

        let tree_mode = |root: &Path| -> i32 {
            let repository = Repository::open(root).required("open executable mode repository");
            let head = repository
                .head()
                .required("read executable mode HEAD")
                .target()
                .required("executable mode HEAD has a target");
            let mode = repository
                .find_commit(head)
                .required("find executable mode HEAD")
                .tree()
                .required("read executable mode tree")
                .get_path(Path::new("src/main.rs"))
                .required("read executable mode tree entry")
                .filemode();
            mode
        };
        let destination_mode_before = tree_mode(destination_root);
        assert_eq!(tree_mode(source_root), 0o100755);
        assert_eq!(destination_mode_before, 0o100755);

        let source_git = Repository::open(source_root).required("open executable DPK source");
        let have_rev = source_git
            .head()
            .required("read executable DPK source HEAD")
            .target()
            .required("executable DPK source HEAD has a target")
            .to_string();
        assert_success(&render_at(source_root, ["change", "feature"]), "change");
        assert_success(&render_at(destination_root, ["change", "target"]), "change");

        let source_context =
            crate::workspace_init::cli_workspace(source_root, "seed").required("open DPK source");
        source_context
            .store
            .open_file(
                "feature",
                OpenedFile {
                    workspace_path: "src/main.rs".to_owned(),
                    depot_path: "//depot/src/main.rs".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open executable DPK source file");
        fs::write(source_root.join("src/main.rs"), b"executable feature\n")
            .required("write executable DPK source");

        let artifact_path = source_root.join("executable.dpk");
        let artifact_arg = artifact_path.to_string_lossy().into_owned();
        assert_success(
            &render_at(
                source_root,
                ["pack", "feature", "-o", artifact_arg.as_str()],
            ),
            "pack",
        );
        let packed = read_archive(&artifact_path).required("read executable DPK archive");
        assert_eq!(packed.manifest.records.len(), 1);
        assert_eq!(packed.manifest.records[0].action, DpkAction::Edit);
        assert_eq!(packed.manifest.records[0].file_type, DpkFileType::Text);
        assert_eq!(packed.manifest.records[0].ocd, "oc_");

        fs::copy(&artifact_path, destination_root.join("executable.dpk"))
            .required("copy executable DPK archive");
        assert_success(
            &render_at(
                destination_root,
                ["apply", "executable.dpk", "-c", "target"],
            ),
            "apply",
        );
        assert_eq!(
            fs::read(destination_root.join("src/main.rs"))
                .required("read executable DPK destination"),
            b"executable feature\n"
        );
        assert_eq!(tree_mode(destination_root), destination_mode_before);
    }

    #[test]
    fn dpk_apply_delete_and_rollback() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        let git = Repository::open(root).required("open DPK safety repository");
        let base = git
            .head()
            .required("read DPK safety HEAD")
            .target()
            .required("DPK safety HEAD has a target");
        let base_bytes = git
            .find_commit(base)
            .required("find DPK safety HEAD")
            .tree()
            .required("read DPK safety tree")
            .get_path(Path::new("src/main.rs"))
            .required("read DPK safety path")
            .id();
        let base_bytes = git
            .find_blob(base_bytes)
            .required("read DPK safety base blob")
            .content()
            .to_vec();
        let delete_manifest = || {
            DpkManifest::new(
                "soda-native",
                "soda",
                "native",
                0,
                vec!["delete safety".to_owned()],
                vec![DpkRecord::new(
                    0,
                    DpkAction::Delete,
                    DpkFileType::Text,
                    "//depot/src/main.rs",
                    1,
                    "//depot/src/main.rs",
                    Some(base_bytes.clone()),
                    None,
                    None,
                )],
            )
        };

        assert_success(&render_at(root, ["change", "target"]), "change");
        write_archive(&root.join("delete.dpk"), &delete_manifest())
            .required("write DPK delete archive");
        assert_success(
            &render_at(root, ["apply", "delete.dpk", "-c", "target"]),
            "apply",
        );
        assert!(!root.join("src/main.rs").exists());
        let opened = assert_success(&render_at(root, ["opened", "-c", "target"]), "opened");
        assert_eq!(
            opened["data"]["changelists"][0]["files"],
            json!([{
                "path": "src/main.rs",
                "cl": "target",
                "rev": "head",
                "action": "delete",
                "type": "text",
            }])
        );

        let drift_repository = TestRepository::new();
        let drift_root = drift_repository.path.as_path();
        assert_success(&render_at(drift_root, ["change", "target"]), "change");
        write_archive(&drift_root.join("delete.dpk"), &delete_manifest())
            .required("write DPK drift archive");
        fs::write(drift_root.join("src/main.rs"), b"drifted bytes\n").required("write DPK drift");
        let drifted = assert_failed(
            &render_at(drift_root, ["apply", "delete.dpk", "-c", "target"]),
            "apply",
        );
        assert!(drifted["error"]
            .as_str()
            .required("read DPK drift refusal")
            .contains("already opened"));
        assert_eq!(
            fs::read(drift_root.join("src/main.rs")).required("read DPK drift bytes"),
            b"drifted bytes\n"
        );

        let rollback_repository = TestRepository::new();
        let rollback_root = rollback_repository.path.as_path();
        assert_success(&render_at(rollback_root, ["change", "target"]), "change");
        let rollback_manifest = DpkManifest::new(
            "soda-native",
            "soda",
            "native",
            0,
            vec!["rollback safety".to_owned()],
            vec![
                DpkRecord::new(
                    0,
                    DpkAction::Add,
                    DpkFileType::Text,
                    "//depot/assets",
                    0,
                    "//depot/assets",
                    None,
                    Some(b"asset file\n".to_vec()),
                    None,
                ),
                DpkRecord::new(
                    1,
                    DpkAction::Add,
                    DpkFileType::Text,
                    "//depot/assets/child.txt",
                    0,
                    "//depot/assets/child.txt",
                    None,
                    Some(b"child file\n".to_vec()),
                    None,
                ),
            ],
        );
        write_archive(&rollback_root.join("rollback.dpk"), &rollback_manifest)
            .required("write DPK rollback archive");
        let rollback = assert_failed(
            &render_at(rollback_root, ["apply", "rollback.dpk", "-c", "target"]),
            "apply",
        );
        assert!(rollback["error"]
            .as_str()
            .required("read DPK rollback error")
            .contains("assets"));
        assert!(!rollback_root.join("assets").exists());
        assert!(!rollback_root.join("assets/child.txt").exists());
        let rollback_pending = cli_workspace(rollback_root, "verify")
            .required("open DPK rollback workspace")
            .store
            .read("verify")
            .required("read DPK rollback pending");
        assert!(rollback_pending.changelists["target"].files.is_empty());
    }

    #[test]
    fn legacy_linked_workspace_journal_records_shared_context() {
        use crate::workspace_paths::WorkspacePaths;
        use git2::WorktreeAddOptions;

        let repository = TestRepository::new();
        let root = repository.path.as_path();
        crate::workspace_init::initialize(root, "linked-journal-main")
            .required("initialize linked journal main workspace");
        let _discovered =
            GitRepository::discover(root).required("discover linked journal main repository");
        let git = Repository::open(root).required("open linked journal main repository");
        let head = git
            .head()
            .required("read linked journal main HEAD")
            .peel_to_commit()
            .required("read linked journal main HEAD commit");
        let branch = git
            .branch("photon-transport-panel", &head, false)
            .required("create linked journal worktree branch");
        let branch_reference = branch.into_reference();
        let linked_path = repository.path.join("photon-transport-panel");
        let mut worktree_options = WorktreeAddOptions::new();
        worktree_options.reference(Some(&branch_reference));
        let _linked_worktree = git
            .worktree(
                "photon-transport-panel",
                &linked_path,
                Some(&worktree_options),
            )
            .required("create linked journal worktree");

        crate::workspace_init::initialize(&linked_path, "linked-journal-linked")
            .required("initialize linked journal shared workspace");
        let shared_meta = WorkspacePaths::from_repo_root(root).meta_path();
        let local_metadata_dir = linked_path.join(".sd");
        fs::create_dir_all(&local_metadata_dir).required("create linked legacy metadata directory");
        fs::copy(shared_meta, local_metadata_dir.join("meta.json"))
            .required("copy shared metadata to linked legacy marker");

        let status = render_at(&linked_path, ["status"]);
        if status.exit_code != SUCCESS_EXIT_CODE {
            return Err(std::io::Error::other(format!(
                "status command setup failure: {}",
                status.stdout
            )))
            .required("linked status command succeeds");
        }

        let authoritative_journal = WorkspacePaths::from_repo_root(root).journal_dir();
        let journal = crate::journal::read_records(&authoritative_journal, isize::MAX);
        if let Some(error) = journal.io_error {
            return Err(std::io::Error::other(format!(
                "authoritative fixture journal read failed: {error}"
            )))
            .required("read authoritative linked journal");
        }
        let observed = journal.records.iter().find_map(|record| match record {
            JournalRecord::Begin {
                command,
                worktree,
                sd_version,
                ..
            } if command == "status" => {
                Some((command.clone(), worktree.clone(), sd_version.clone()))
            }
            _ => None,
        });

        assert_eq!(
            observed,
            Some((
                "status".to_owned(),
                Some("photon-transport-panel".to_owned()),
                Some(env!("CARGO_PKG_VERSION").to_owned()),
            )),
            "linked commands must record shared workspace and worktree context"
        );
    }

    #[test]
    fn runtime_journal_append_failures_are_surfaced_without_replacing_command_result() {
        use crate::workspace_paths::WorkspacePaths;

        let repository = TestRepository::new();
        let root = repository.path.as_path();
        crate::workspace_init::initialize(root, "journal-write-failure")
            .required("initialize journal failure repository");
        let journal_dir = WorkspacePaths::from_repo_root(root).journal_dir();
        fs::write(&journal_dir, b"fixture-owned invalid journal directory")
            .required("create fixture-owned invalid journal directory");

        let output = render_at(root, ["status"]);
        assert_eq!(
            output.exit_code, SUCCESS_EXIT_CODE,
            "journal append failures must not replace the successful command result"
        );
        let response: Value =
            serde_json::from_str(&output.stdout).required("parse retained status command result");
        assert_eq!(response["ok"], Value::Bool(true));
        let errors = response["journalWriteErrors"]
            .as_array()
            .required("surface journal append failures in the command output");
        assert_eq!(
            errors.len(),
            2,
            "both journal record writes must be reported"
        );
        assert!(errors[0]
            .as_str()
            .required("read Begin journal write error")
            .contains("Begin"));
        assert!(errors[1]
            .as_str()
            .required("read End journal write error")
            .contains("End"));
    }

    #[test]
    fn shelf_save_and_delete_use_repo_shelves_lock_narrowly() {
        use crate::workspace_paths::WorkspacePaths;

        let repository = TestRepository::new();
        let root = repository.path.as_path();
        assert_eq!(render_at(root, ["init"]).exit_code, SUCCESS_EXIT_CODE);
        fs::write(root.join("tracked.txt"), b"initial\n").required("seed tracked file");
        let context = super::workspace_context(root).required("resolve workspace context");
        context
            .store
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: "tracked.txt".to_owned(),
                    depot_path: "//depot/tracked.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: String::new(),
                    opened_at: "seed".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "seed",
            )
            .required("open added file");

        let paths = WorkspacePaths::from_repo_root(root);
        let fast = crate::locks::LockOptions::default()
            .with_max_retries(0)
            .with_retry_backoff(1.0, std::time::Duration::ZERO, std::time::Duration::ZERO);

        // Holding RepoShelves must block shelf save.
        let mut shelves_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::repo_shelves(paths.root()),
            fast.clone(),
        )
        .required("hold repo shelves lock");
        let save_err = super::run_shelf_save_with_lock_options(&[], root, fast.clone())
            .required_err("shelf save must contend on repo shelves lock");
        assert!(matches!(save_err, super::CliCommandError::Failed(_)));
        shelves_guard
            .release()
            .required("release repo shelves lock");

        // Save succeeds once RepoShelves is free.
        let saved = super::run_shelf_save_with_lock_options(&[], root, fast.clone())
            .required("shelf save should succeed");
        let shelf_id = saved[0]["id"]
            .as_str()
            .required("saved shelf id")
            .to_owned();

        // Holding RepoShelves must block shelf delete.
        let mut shelves_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::repo_shelves(paths.root()),
            fast.clone(),
        )
        .required("hold repo shelves lock before delete");
        let delete_err = super::run_shelf_delete_with_lock_options(
            std::slice::from_ref(&shelf_id),
            root,
            fast.clone(),
        )
        .required_err("shelf delete must contend on repo shelves lock");
        assert!(matches!(delete_err, super::CliCommandError::Failed(_)));
        shelves_guard
            .release()
            .required("release repo shelves lock");

        // Holding an unrelated worktree lock must NOT block shelf delete.
        let context = super::workspace_context(root).required("resolve workspace context");
        let mut wt_guard = crate::locks::acquire_resource(
            &crate::locks::LockResource::worktree(paths.root(), &context.worktree),
            fast.clone(),
        )
        .required("hold worktree lock");
        let deleted = super::run_shelf_delete_with_lock_options(&[shelf_id], root, fast)
            .required("shelf delete must not require worktree lock");
        assert_eq!(deleted[0]["deleted"], Value::Bool(true));
        wt_guard.release().required("release worktree lock");
    }

    #[test]
    fn forced_move_pending_failure_preserves_overwritten_bytes_and_recovery_snapshot() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src.txt"), "source-bytes\n").required("write src");
        fs::write(root.join("dst.txt"), "precious-destination-bytes\n").required("write dst");
        let git_repo = Repository::open(root).required("open test repo");
        let parent = git_repo
            .head()
            .required("read HEAD")
            .peel_to_commit()
            .required("peel HEAD");
        let mut index = git_repo.index().required("read index");
        index.add_path(Path::new("src.txt")).required("stage src");
        index.add_path(Path::new("dst.txt")).required("stage dst");
        let tree_id = index.write_tree().required("write tree");
        index.write().required("persist index");
        let tree = git_repo.find_tree(tree_id).required("find tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        git_repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "seed move files",
                &tree,
                &[&parent],
            )
            .required("commit seed");
        crate::workspace_init::initialize(root, "seed").required("init soda");

        let args = vec!["-f".to_owned(), "src.txt".to_owned(), "dst.txt".to_owned()];
        let error = super::run_move_with_pending_applier(
            &args,
            root,
            Some("forced-move-pending-fail"),
            |_context, _plan, _parsed, _timestamp| {
                Err(crate::move_ops::MoveError::Failed(
                    "injected pending failure".to_owned(),
                ))
            },
        )
        .required_err("forced move must fail when pending update fails");
        assert!(
            matches!(error, super::CliCommandError::Failed(_)),
            "unexpected error variant: {error:?}"
        );

        // Overwritten destination bytes and source file must both survive intact,
        // and the before-snapshot must never have been destroyed on pending failure.
        assert_eq!(
            fs::read_to_string(root.join("dst.txt")).required("read dst after rollback"),
            "precious-destination-bytes\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("src.txt")).required("read src after rollback"),
            "source-bytes\n"
        );
        let leftovers: Vec<_> = fs::read_dir(root)
            .required("list repo root")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".sd-move-backup-")
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "rollback must not leave backup temp files behind: {leftovers:?}"
        );
    }

    #[test]
    fn forced_move_failed_rollback_preserves_before_snapshot_on_disk() {
        let repository = TestRepository::new();
        let root = repository.path.as_path();
        fs::write(root.join("src.txt"), "source-bytes\n").required("write src");
        fs::write(root.join("dst.txt"), "precious-destination-bytes\n").required("write dst");
        let git_repo = Repository::open(root).required("open test repo");
        let parent = git_repo
            .head()
            .required("read HEAD")
            .peel_to_commit()
            .required("peel HEAD");
        let mut index = git_repo.index().required("read index");
        index.add_path(Path::new("src.txt")).required("stage src");
        index.add_path(Path::new("dst.txt")).required("stage dst");
        let tree_id = index.write_tree().required("write tree");
        index.write().required("persist index");
        let tree = git_repo.find_tree(tree_id).required("find tree");
        let signature =
            Signature::now("Soda Test", "soda-test@example.invalid").required("signature");
        git_repo
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "seed move files",
                &tree,
                &[&parent],
            )
            .required("commit seed");
        crate::workspace_init::initialize(root, "seed").required("init soda");

        let args = vec!["-f".to_owned(), "src.txt".to_owned(), "dst.txt".to_owned()];
        let error = super::run_move_with_pending_applier(
            &args,
            root,
            Some("forced-move-rollback-fail"),
            |context, _plan, _parsed, _timestamp| {
                // Obstruct the original source path with a non-empty directory so rollback
                // cannot rename dst.txt back onto src.txt.
                let blocker = context.repo_root.join("src.txt");
                fs::create_dir_all(blocker.join("nested")).required("create rollback blocker");
                fs::write(blocker.join("nested").join("lock.txt"), b"x")
                    .required("populate rollback blocker");
                Err(crate::move_ops::MoveError::Failed(
                    "injected pending failure".to_owned(),
                ))
            },
        )
        .required_err("forced move must fail when pending update and rollback fail");
        let message = match error {
            super::CliCommandError::Failed(msg) => msg,
            other => panic!("expected Failed error, got {other:?}"),
        };
        assert!(
            message.contains("recovery snapshot preserved at '"),
            "error must report preserved recovery snapshot: {message}"
        );
        let snapshot_path = message
            .split("recovery snapshot preserved at '")
            .nth(1)
            .and_then(|tail| tail.strip_suffix('\''))
            .required("extract snapshot path from error");
        assert!(
            Path::new(snapshot_path).exists(),
            "before-snapshot must remain on disk at '{snapshot_path}'"
        );
    }

    #[test]
    fn preprocess_public_args_preserves_home_flag_after_end_of_options() {
        let args = ["diff", "--", "--home", "foo"].map(str::to_owned).to_vec();
        let (remaining, explicit_home) =
            super::preprocess_public_args_inner(&args).required("preprocess args");
        assert_eq!(
            explicit_home, None,
            "--home after `--` must be treated as a positional filename, not a home override"
        );
        assert_eq!(remaining, args);
    }

    #[test]
    fn every_schema_catalog_command_and_sidequest_review_dispatch() {
        let schema: Value = serde_json::from_str(include_str!("schema_catalog.json"))
            .required("parse schema_catalog.json");
        let commands = schema["commands"].as_array().required("schema commands");
        for entry in commands {
            let path: Vec<String> = entry["path"]
                .as_array()
                .required("command path")
                .iter()
                .map(|part| part.as_str().required("path token").to_owned())
                .collect();
            assert!(
                super::is_public_dispatch_command(&path[0]),
                "schema command `{}` must be recognized by public dispatch",
                path.join(" ")
            );
            // Verify command_contract does not reject the advertised path as an unknown subcommand.
            if let Err(error) = crate::command_contract::validate(&path) {
                assert!(
                    !error.message.contains("unknown command"),
                    "command_contract rejected schema path `{}` as unknown: {}",
                    path.join(" "),
                    error.message
                );
            }
        }

        // Verify `sd sidequest review <name>` dispatches cleanly (advertised in schema_catalog.json).
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let root =
            std::env::temp_dir().join(format!("soda-c1-sidequest-review-{}", uuid::Uuid::new_v4()));
        let home = root.join("home");
        let repo_dir = root.join("repo");
        fs::create_dir_all(&home).required("create home");
        fs::create_dir_all(&repo_dir).required("create repo");
        let _cleanup = Cleanup(root);

        let git_repo = Repository::init(&repo_dir).required("init repo");
        fs::write(repo_dir.join("a.txt"), "hello\n").required("write file");
        let mut index = git_repo.index().required("index");
        index.add_path(Path::new("a.txt")).required("add a.txt");
        let tree_id = index.write_tree().required("write tree");
        let tree = git_repo.find_tree(tree_id).required("find tree");
        let sig = Signature::now("Soda Test", "soda-test@example.invalid").required("sig");
        git_repo
            .commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .required("commit");
        crate::workspace_init::initialize(&repo_dir, "seed").required("init soda");

        let start_out = super::render_at(
            &repo_dir,
            vec![
                "--home".to_owned(),
                home.to_string_lossy().into_owned(),
                "sidequest".to_owned(),
                "start".to_owned(),
                "review-target".to_owned(),
                "-s".to_owned(),
                "off".to_owned(),
            ],
        );
        assert_eq!(
            start_out.exit_code, 0,
            "start sidequest failed: {}",
            start_out.stdout
        );

        let review_out = super::render_at(
            &repo_dir,
            vec![
                "--home".to_owned(),
                home.to_string_lossy().into_owned(),
                "sidequest".to_owned(),
                "review".to_owned(),
                "review-target".to_owned(),
            ],
        );
        assert_eq!(
            review_out.exit_code, 0,
            "sidequest review must dispatch and succeed, got: {}",
            review_out.stdout
        );
        let parsed: Value = serde_json::from_str(&review_out.stdout).required("parse review JSON");
        assert_eq!(parsed["ok"], Value::Bool(true));
        assert_eq!(
            parsed["data"][0]["status"],
            Value::String("active".to_owned())
        );
        assert_eq!(
            parsed["data"][0]["name"],
            Value::String("review-target".to_owned())
        );
        assert_eq!(
            parsed["data"][0]["reviewCommands"],
            serde_json::json!(["sd diff -s review-target", "sd vdiff -s review-target"])
        );
    }
}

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
    assert_snapshot_ownership_supported, capture_history_snapshot, read_scoped_sidequests,
    SnapshotCaptureInput,
};
use crate::undo::{
    begin_history_restore_with_drift, prepare_history_restore, read_history, read_restore_record,
    read_snapshot_manifest, read_undo_retention, record_successful_mutation_with_retention,
    resume_history_restore, snapshot_path, validate_event_id, HistoryDirection, SnapshotLabel,
    UndoOperation, UndoSnapshotRef, UndoStashEntry, UndoStatus,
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
use crate::{
    rel_repo_path, shelf, shelf_manifest, workspace_ops, CliCommandError, GitRepository,
    GitRepositoryError, GitSignature,
};
use git2::{Repository, Status, StatusOptions};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

use crate::{
    COMMAND_ERROR_EXIT_CODE, INVALID_INPUT_EXIT_CODE, SCHEMA_VERSION, SUCCESS_EXIT_CODE, VERSION,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum JournalCapturePolicy {
    Capture,
    SkipSelfReferentialJournal,
    SkipOffRampUninit,
    SkipReadOnlyRemove,
    SkipNonWorkspace,
}

fn journal_capture_policy(command: &str, staging_read_only: bool) -> JournalCapturePolicy {
    match command {
        "journal" => JournalCapturePolicy::SkipSelfReferentialJournal,
        "uninit" => JournalCapturePolicy::SkipOffRampUninit,
        "remove" if staging_read_only => JournalCapturePolicy::SkipReadOnlyRemove,
        "sidequest" => JournalCapturePolicy::Capture,
        _ if !is_workspace_command(command) => JournalCapturePolicy::SkipNonWorkspace,
        _ => JournalCapturePolicy::Capture,
    }
}

mod assign_status;
mod dispatch;
mod helpers;
mod journal_and_chunks;
pub mod path_list;
mod shelf_commands;
mod submit;
mod workspace_commands;

#[cfg(test)]
pub(crate) use dispatch::run_config_command;
use dispatch::*;
use helpers::*;
use journal_and_chunks::*;
use shelf_commands::*;
use submit::*;
use workspace_commands::*;

pub(super) use crate::workspace_init::{
    reconcile_auto_discovered_files, reconcile_auto_discovered_files_scoped,
    reconcile_auto_discovered_files_scoped_with_lock, reconcile_auto_discovered_files_with_lock,
    reconcile_auto_discovered_submit_files,
};
pub(crate) use journal_and_chunks::run_review_chunk;
pub(crate) use workspace_commands::revert_file_chunk_journaled;

const _LEGACY_HELP_TEXT: &str = "\
sd v0.1.0 (soda-rs)

Usage: sd <command> [options]

Options:
  -h          Show this help text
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
  chunk -u <file>:<start>-<end>         Return changed chunks to default
  chunks [<path>]                       Read changed chunk ownership
  conflicts                             Read native whole-file conflicts
  resolve <file> -r mine|other|base       Resolve one native index conflict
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
  recovery [scan|export|import|fix|shelve] Inspect or repair stale checkout state
  repair [-n] [-p]                      Repair the default stream from upstream
  sidequest <verb> [name]               Manage sidequest worktrees
  rewind [-n] [-f] <path-or-pattern>...  Restore tracked files from a revision
  clean [-n] [-x]                         Archive and remove untracked files
";
const VERSION_TEXT: &str = concat!("sd v", env!("CARGO_PKG_VERSION"), "\n");
pub(crate) const USAGE_HINT: &str = "Run 'sd help' for usage.";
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

pub fn output_to_stderr(raw_args: &[String]) -> bool {
    let Ok((args, _)) = preprocess_public_args_inner(raw_args) else {
        return false;
    };
    // A report makes the help text a JSON result. A global switch such as `-h` has no report.
    if crate::perf::requested(raw_args)
        && args
            .first()
            .is_some_and(|command| !command.starts_with('-'))
    {
        return false;
    }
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

pub(crate) fn render_non_interactive_at<P, I, S>(repo_root: P, args: I) -> CliOutput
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
    let (args, cli_config) = match preprocess_public_args_inner(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => return preprocess_error(&raw_args, &error, started_at),
    };
    let _config_guard = crate::config::ScopedCliConfigGuard::new(cli_config);
    render_non_interactive_preprocessed_at(repo_root, args, started_at)
}

pub(crate) fn render_non_interactive_preprocessed_at<P: AsRef<Path>>(
    repo_root: P,
    args: Vec<String>,
    started_at: Instant,
) -> CliOutput {
    if let Some(help_or_error) = preflight_public_command(&args, started_at) {
        return help_or_error;
    }
    if let Some(command) = args
        .first()
        .filter(|command| matches!(command.as_str(), "vdiff" | "tdiff"))
    {
        return CliOutput {
            stdout: error_envelope(
                command,
                &format!("soda: interactive viewer '{command}' cannot run inside a review action."),
                None,
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: COMMAND_ERROR_EXIT_CODE,
        };
    }
    render_non_interactive_body(repo_root, args, started_at)
}

pub(crate) fn preflight_public_command(args: &[String], started_at: Instant) -> Option<CliOutput> {
    let _sample = crate::perf::sample("runtime:preflight");
    if let Some(command) = args.first() {
        let global_text_command = matches!(command.as_str(), "-h" | "-V");
        if !global_text_command && !is_public_dispatch_command(command) {
            let help_requested = args
                .iter()
                .take_while(|arg| arg.as_str() != "--")
                .any(|arg| arg == "-h");
            if help_requested {
                return Some(CliOutput {
                    stdout: crate::help::render_top_level()
                        .unwrap_or_else(|error| format!("soda: internal error: {error}\n")),
                    stderr: String::new(),
                    exit_code: SUCCESS_EXIT_CODE,
                });
            }
            return Some(unknown_command_output(command, started_at));
        }
    }
    if let Some(help) = crate::command_contract::render_help(args) {
        return Some(CliOutput {
            stdout: help.to_owned(),
            stderr: String::new(),
            exit_code: SUCCESS_EXIT_CODE,
        });
    }
    if let Err(error) = crate::command_contract::validate(args) {
        return Some(CliOutput {
            stdout: commander_error_envelope(
                &error.command,
                &error.message,
                error.missing_parameter.as_deref(),
                started_at.elapsed().as_millis(),
            ),
            stderr: String::new(),
            exit_code: INVALID_INPUT_EXIT_CODE,
        });
    }
    None
}

/// Stops a command before it reads or changes a workspace in a format that this binary does not
/// support. The commands in the list repair, explain, or replace sd.
pub(crate) fn refuse_format_mismatch(
    repo_root: &Path,
    args: &[String],
    started_at: Instant,
) -> Option<CliOutput> {
    let command = args.first()?;
    if matches!(
        command.as_str(),
        "doctor" | "help" | "schema" | "report" | "update" | "-h" | "-V"
    ) || args.iter().any(|arg| arg == "-h")
    {
        return None;
    }
    let _sample = crate::perf::sample("runtime:check-format");
    let mismatch = crate::workspace_init::format_mismatch(repo_root)?;
    Some(CliOutput {
        stdout: format!(
            "{{\"ok\":false,\"command\":\"{}\",\"schemaVersion\":{},\"timingMs\":{},\"error\":\"{}\",\"hint\":\"{}\",\"reason\":\"{}\",\"foundVersion\":{},\"requiredVersion\":{}}}\n",
            escape_json(command),
            SCHEMA_VERSION,
            started_at.elapsed().as_millis(),
            escape_json(&format!("soda: {}", mismatch.error())),
            escape_json(mismatch.hint()),
            mismatch.reason(),
            mismatch.found,
            crate::workspace_init::META_VERSION,
        ),
        stderr: String::new(),
        exit_code: COMMAND_ERROR_EXIT_CODE,
    })
}

pub(crate) fn render_non_interactive_body<P: AsRef<Path>>(
    repo_root: P,
    args: Vec<String>,
    started_at: Instant,
) -> CliOutput {
    let mut phases = crate::perf::Steps::start("runtime:build-context");
    if let Some(output) = refuse_format_mismatch(repo_root.as_ref(), &args, started_at) {
        return output;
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
    let early_repository = if lifecycle_requires_typed_ownership_guard(&args) {
        let discovered = match crate::git_engine::GitRepository::discover(repo_root.as_ref()) {
            Ok(repository) => Some(repository),
            Err(crate::git_engine::GitRepositoryError::Discover(ref details))
                if details.code == "NotFound" =>
            {
                None
            }
            Err(error) => {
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
        };
        if let Some(repository) = discovered.as_ref() {
            if let Err(error) = crate::snapshot::assert_native_ownership_for_repository(repository)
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
        discovered
    } else {
        None
    };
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
    let pack_archive_inspection = is_pack_archive_inspection(&args);
    let staging_managed =
        !pack_archive_inspection && manages_staged_index(&args, staging_read_only);
    let status_defers_staged_scan = staging_managed
        && staging_read_only
        && matches!(args.first().map(String::as_str), Some("status" | "opened"));
    let (mut staging_message, discovered_repository) = if status_defers_staged_scan {
        // WHY: `sd status` already computes HEAD-to-index status inside its own libgit2 status
        // pass; discovering once here avoids both a second discover and a duplicate diff_tree_to_index.
        match early_repository {
            Some(repository) => (None, Some(repository)),
            None => match crate::git_engine::GitRepository::discover(repo_root.as_ref()) {
                Ok(repository) => (None, Some(repository)),
                Err(crate::git_engine::GitRepositoryError::Discover(ref details))
                    if details.code == "NotFound" =>
                {
                    (None, None)
                }
                Err(error) => (
                    Some(format!(
                        "warning: could not inspect staged index content: {error}"
                    )),
                    None,
                ),
            },
        }
    } else if staging_managed {
        match prepare_staged_index_with_repository(
            repo_root.as_ref(),
            &args,
            staging_read_only,
            early_repository,
        ) {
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
        (None, early_repository)
    };
    let mut hook_journal = Vec::new();
    let mut start_diagnostics = Vec::new();
    let mut runtime_journal = if !pack_archive_inspection
        && args.first().is_some_and(|command| {
            journal_capture_policy(command, staging_read_only) == JournalCapturePolicy::Capture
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
    let pre_staging_fingerprint = if staging_managed && !staging_read_only {
        discovered_repository
            .as_ref()
            .and_then(StagedIndexFingerprint::capture)
    } else {
        None
    };
    let command_takes_repository = matches!(
        args.first().map(String::as_str),
        Some(
            "pull"
                | "push"
                | "sync"
                | "sidequest"
                | "pack"
                | "merge"
                | "continue"
                | "abort"
                | "shelf"
                | "assign"
        )
    );
    let known_git_dir = discovered_repository
        .as_ref()
        .map(|repository| repository.info().git_dir.clone());
    let (mut status_repository, mut command_repository) = if status_defers_staged_scan {
        (discovered_repository, None)
    } else if command_takes_repository {
        (None, discovered_repository)
    } else {
        drop(discovered_repository);
        (None, None)
    };
    phases.next("runtime:command");
    let mut post_fingerprint_unchanged: Option<bool> = None;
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
            [command, rest @ ..] if command == "sidequest" => run_sidequest_command(
                rest,
                repo_root.as_ref(),
                command_repository.take(),
                started_at,
            ),
            [command, rest @ ..] if is_workspace_command(command) => {
                let lifecycle = match prepare_lifecycle_dispatch(
                    command,
                    rest,
                    repo_root.as_ref(),
                    command_repository.as_ref(),
                ) {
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
                let command_result = if status_defers_staged_scan && command == "status" {
                    match crate::status::run_with_repository(
                        dispatch_args,
                        repo_root.as_ref(),
                        status_repository.as_ref(),
                    ) {
                        Ok(result) => {
                            if result.has_staged_or_conflicted {
                                if let Some(repository) = status_repository.as_ref() {
                                    staging_message =
                                        staged_index_warning_for_repository(repository);
                                }
                            }
                            Ok(result.value)
                        }
                        Err(error) => {
                            if let Some(repository) = status_repository.as_ref() {
                                staging_message = staged_index_warning_for_repository(repository);
                            }
                            Err(match error {
                                crate::status::StatusError::Invalid(message) => {
                                    CliCommandError::Invalid(message)
                                }
                                crate::status::StatusError::Failed(message) => {
                                    CliCommandError::Failed(message)
                                }
                            })
                        }
                    }
                } else if status_defers_staged_scan && command == "opened" {
                    match run_opened_with_repository(
                        dispatch_args,
                        repo_root.as_ref(),
                        status_repository.take(),
                    ) {
                        Ok(result) => {
                            if result.has_staged_or_conflicted {
                                staging_message =
                                    staged_index_warning_for_repository(&result.repository);
                            }
                            let _sample = crate::perf::sample("git:close");
                            drop(result.repository);
                            Ok(result.value)
                        }
                        Err(error) => {
                            if let Ok(repository) =
                                crate::git_engine::GitRepository::discover(repo_root.as_ref())
                            {
                                staging_message = staged_index_warning_for_repository(&repository);
                            }
                            Err(error)
                        }
                    }
                } else if command == "assign" {
                    run_assign_with_repository(
                        dispatch_args,
                        repo_root.as_ref(),
                        command_repository.take(),
                    )
                } else {
                    run_workspace_command(
                        command,
                        dispatch_args,
                        repo_root.as_ref(),
                        runtime_journal
                            .as_ref()
                            .map(|capture| capture.event_id.as_str()),
                        &mut hook_journal,
                        &mut command_repository,
                    )
                };
                match command_result {
                    Ok(data) => {
                        let after_head = lifecycle.as_ref().and_then(|dispatch| {
                            let unchanged = *post_fingerprint_unchanged.get_or_insert_with(|| {
                                pre_staging_fingerprint
                                    .as_ref()
                                    .is_some_and(StagedIndexFingerprint::matches_current)
                            });
                            if unchanged {
                                dispatch.before_head.clone()
                            } else {
                                if command_repository.is_none() {
                                    command_repository = open_post_command_repository(
                                        command,
                                        repo_root.as_ref(),
                                        known_git_dir.as_deref(),
                                    );
                                }
                                command_repository
                                    .as_ref()
                                    .and_then(|repository| repository.head_commit().ok())
                                    .map(|head| head.to_string())
                            }
                        });
                        match attach_lifecycle_hook(
                            command,
                            &data,
                            lifecycle.as_ref(),
                            after_head.as_deref(),
                            repo_root.as_ref(),
                            command_repository.as_ref(),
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
    phases.next("runtime:finish");
    if let Some(message) = &staging_message {
        output.stderr.push_str("soda: ");
        output.stderr.push_str(message);
        output.stderr.push('\n');
    }
    if staging_managed
        && !staging_read_only
        && !post_fingerprint_unchanged.unwrap_or_else(|| {
            pre_staging_fingerprint
                .as_ref()
                .is_some_and(StagedIndexFingerprint::matches_current)
        })
    {
        match prepare_staged_index_with_repository(
            repo_root.as_ref(),
            &args,
            false,
            command_repository.take(),
        ) {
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

fn is_pack_archive_inspection(args: &[String]) -> bool {
    if args.first().map(String::as_str) != Some("pack") {
        return false;
    }
    let mut has_inspect_or_verify = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "-i" | "-v" => has_inspect_or_verify = true,
            "-s" | "-d" | "-p" | "-o" => {
                return false;
            }
            _ => {}
        }
    }
    has_inspect_or_verify
}

fn manages_staged_index(args: &[String], read_only: bool) -> bool {
    if args.is_empty() {
        return true;
    }
    match (args[0].as_str(), args.get(1).map(String::as_str)) {
        (
            "submit" | "resolve" | "revert" | "remove" | "merge" | "abort" | "continue"
            | "conflicts",
            _,
        )
        | ("doctor", Some("fix")) => false,
        ("stream", Some("bind")) => false,
        ("recovery", Some("import")) => false,
        ("pull", _) if args.iter().any(|arg| arg == "-f") => false,
        ("unsubmit", _) => read_only,
        ("apply", _) => read_only,
        _ => true,
    }
}

struct StagedIndexFingerprint {
    git_dir: PathBuf,
    head_bytes: Vec<u8>,
    loose_ref: Option<(PathBuf, Vec<u8>)>,
    index_len: u64,
    index_tail: [u8; 32],
}

impl StagedIndexFingerprint {
    /// Captures the exact HEAD target and trailing `.git/index` checksum bytes
    /// after a clean pre-command staged-index check.
    fn capture(repository: &GitRepository) -> Option<Self> {
        let info = repository.info();
        let git_dir = info.git_dir.clone();
        let (index_len, index_tail) = read_index_tail(&git_dir.join("index"))?;
        let head_bytes = std::fs::read(git_dir.join("HEAD")).ok()?;
        let trimmed = trim_ascii_line(&head_bytes);
        let loose_ref = if let Some(rest) = trimmed.strip_prefix(b"ref: ") {
            let ref_name = std::str::from_utf8(rest).ok()?;
            if !ref_name.starts_with("refs/heads/") || ref_name.contains("..") {
                return None;
            }
            let ref_path = info.common_git_dir.join(ref_name);
            let ref_bytes = std::fs::read(&ref_path).ok()?;
            Some((ref_path, ref_bytes))
        } else {
            None
        };
        Some(Self {
            git_dir,
            head_bytes,
            loose_ref,
            index_len,
            index_tail,
        })
    }

    /// Returns `true` only when `.git/index` length plus trailing checksum bytes
    /// and the resolved `HEAD` ref bytes match the pre-command snapshot.
    fn matches_current(&self) -> bool {
        let Some((index_len, index_tail)) = read_index_tail(&self.git_dir.join("index")) else {
            return false;
        };
        if index_len != self.index_len || index_tail != self.index_tail {
            return false;
        }
        let Ok(head_bytes) = std::fs::read(self.git_dir.join("HEAD")) else {
            return false;
        };
        if head_bytes != self.head_bytes {
            return false;
        }
        if let Some((ref_path, expected_bytes)) = &self.loose_ref {
            let Ok(current_bytes) = std::fs::read(ref_path) else {
                return false;
            };
            if current_bytes != *expected_bytes {
                return false;
            }
        }
        true
    }
}

fn read_index_tail(index_path: &Path) -> Option<(u64, [u8; 32])> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(index_path).ok()?;
    let len = file.metadata().ok()?.len();
    // WHY: Every valid Git index ends with a 20-byte SHA-1 or 32-byte SHA-256
    // checksum over the entire file, and has at least a 12-byte header.
    if len < 32 {
        return None;
    }
    file.seek(SeekFrom::End(-32)).ok()?;
    let mut tail = [0u8; 32];
    file.read_exact(&mut tail).ok()?;
    Some((len, tail))
}

fn trim_ascii_line(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

fn staged_index_warning_for_repository(repository: &GitRepository) -> Option<String> {
    match repository.staged_index_paths() {
        Ok(paths) if paths.is_empty() => None,
        Ok(paths) => Some(format!(
            "warning: {} path(s) have staged index content; Soda does not use staging. Run `sd doctor fix` to back up the index and unstage it without changing worktree files.",
            paths.len()
        )),
        Err(error) => Some(format!(
            "warning: could not inspect staged index content: {error}"
        )),
    }
}

fn prepare_staged_index_with_repository(
    repo_root: &Path,
    args: &[String],
    read_only: bool,
    provided_repository: Option<GitRepository>,
) -> Result<(Option<String>, Option<GitRepository>), crate::git_engine::GitRepositoryError> {
    let _sample = crate::perf::sample("runtime:check-staged-index");
    if args.is_empty()
        || matches!(args[0].as_str(), "-h" | "-V" | "help" | "schema" | "clone")
        || (args[0] == "init" && args.len() > 1)
        || (args[0] == "doctor" && args.get(1).is_some_and(|arg| arg == "fix"))
    {
        return Ok((None, None));
    }
    let repository = match provided_repository {
        Some(repository) => repository,
        None => match crate::git_engine::GitRepository::discover(repo_root) {
            Ok(repository) => repository,
            Err(crate::git_engine::GitRepositoryError::Discover(ref details))
                if details.code == "NotFound" =>
            {
                return Ok((None, None));
            }
            Err(error) => return Err(error),
        },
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

pub(crate) fn progress_command(args: &[String]) -> String {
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

#[derive(Debug)]
pub(crate) enum PreprocessError {
    DisallowedFlag(String),
    InvalidGlobalConfig(String),
}

fn publication_error(error: crate::remote_sync::RemoteSyncError) -> CliCommandError {
    use crate::remote_sync::RemoteSyncError;
    match error {
        RemoteSyncError::Invalid(message) => CliCommandError::Invalid(message),
        RemoteSyncError::Publication(code, error) => CliCommandError::FailedWithDetail {
            error,
            hint: "Check the publication binding and review the live destination again.",
            detail: json!({"code":code}).to_string(),
        },
        RemoteSyncError::Rebase(error, detail, hint) => CliCommandError::FailedWithDetail {
            error,
            hint,
            detail: detail.to_string(),
        },
        other => CliCommandError::Failed(other.to_string()),
    }
}

pub fn extract_global_config_overrides(
    args: &[String],
) -> Result<(Vec<String>, crate::config::CliConfigOverrides), String> {
    let mut overrides = crate::config::CliConfigOverrides::default();
    let mut index = 0;
    let command = crate::perf::command_start(args);
    let mut remaining = args[command..].to_vec();
    while index < command {
        index += 1;
        if crate::perf::is_capture_flag(&args[index - 1]) {
            // WHY: The executable passes only the remaining arguments to the library, which looks
            // for this flag. The command name must stay first.
            if !remaining.is_empty() {
                remaining.insert(1, args[index - 1].clone());
            }
            continue;
        }
        let Some(pair) = args.get(index) else {
            return Err("missing -g value (expected <key>=<value>).".to_owned());
        };
        crate::config::parse_cli_override(pair, &mut overrides)?;
        index += 1;
    }
    Ok((remaining, overrides))
}

pub(crate) fn preprocess_public_args_inner(
    args: &[String],
) -> Result<(Vec<String>, crate::config::CliConfigOverrides), PreprocessError> {
    let (stripped, cli_config) =
        extract_global_config_overrides(args).map_err(PreprocessError::InvalidGlobalConfig)?;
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
        if crate::perf::is_capture_flag(arg) {
            index += 1;
            continue;
        }
        if is_public_long_flag(arg) || is_public_multi_character_short_flag(arg) {
            return Err(PreprocessError::DisallowedFlag(arg.clone()));
        }
        remaining.push(arg.clone());
        index += 1;
    }
    Ok((remaining, cli_config))
}

fn is_public_long_flag(arg: &str) -> bool {
    arg.strip_prefix("--")
        .and_then(|suffix| suffix.chars().next())
        .is_some_and(|character| character.is_ascii_alphabetic() || character == '_')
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

pub(crate) fn preprocess_error(
    args: &[String],
    error: &PreprocessError,
    started_at: Instant,
) -> CliOutput {
    match error {
        PreprocessError::DisallowedFlag(flag) => public_flag_error(args, flag, started_at),
        PreprocessError::InvalidGlobalConfig(message) => {
            let command = command_name_from_args(args).unwrap_or("sd");
            CliOutput {
                stdout: usage_error_envelope(
                    command,
                    &format!("soda: {message}"),
                    "Use -g <key>=<value> before the command.",
                    "sd help config",
                    started_at.elapsed().as_millis(),
                ),
                stderr: String::new(),
                exit_code: INVALID_INPUT_EXIT_CODE,
            }
        }
    }
}

pub(crate) fn public_flag_error(args: &[String], flag: &str, started_at: Instant) -> CliOutput {
    let command = command_name_from_args(args).unwrap_or("sd");
    let (hint, schema) = match crate::schema::public_flag_usage_from_args(args) {
        Some((schema_path, usage)) => (
            format!("{PUBLIC_FLAG_HINT} Usage: {usage}."),
            format!("sd schema {schema_path}"),
        ),
        None => (PUBLIC_FLAG_HINT.to_owned(), format!("sd schema {command}")),
    };
    CliOutput {
        stdout: usage_error_envelope(
            command,
            &format!("soda: public flag {flag} is not allowed. Use a single-letter flag."),
            &hint,
            &schema,
            started_at.elapsed().as_millis(),
        ),
        stderr: String::new(),
        exit_code: INVALID_INPUT_EXIT_CODE,
    }
}

pub(crate) fn command_name_from_args(args: &[String]) -> Option<&str> {
    args[crate::perf::command_start(args)..]
        .iter()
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
    discovered_repository: Option<&GitRepository>,
) -> Result<Option<LifecycleDispatch>, String> {
    let _sample = crate::perf::sample("hook:prepare");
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
    let before_head = match discovered_repository {
        Some(repository) => repository.head_commit().ok().map(|head| head.to_string()),
        None => read_repository_head(repo_root),
    };
    Ok(Some(LifecycleDispatch {
        dispatch_args,
        no_hooks,
        preview,
        before_head,
    }))
}

fn read_repository_head(repo_root: &Path) -> Option<String> {
    GitRepository::discover(repo_root)
        .ok()
        .and_then(|repository| repository.head_commit().ok())
        .map(|head| head.to_string())
}

fn open_post_command_repository(
    command: &str,
    repo_root: &Path,
    known_git_dir: Option<&Path>,
) -> Option<GitRepository> {
    if !matches!(command, "init" | "uninit" | "clone") {
        if let Some(git_dir) = known_git_dir {
            if let Ok(repository) = GitRepository::open(git_dir) {
                return Some(repository);
            }
        }
    }
    GitRepository::discover(repo_root).ok()
}

fn attach_lifecycle_hook(
    command: &str,
    data: &Value,
    lifecycle: Option<&LifecycleDispatch>,
    after_head: Option<&str>,
    repo_root: &Path,
    open_repository: Option<&GitRepository>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<(Value, Option<crate::hook_protocol::HookResultV1>), String> {
    let _sample = crate::perf::sample("hook:finish");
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
            // An unbound named stream also reports `rebased`, but it never ran this hook.
            let rebased = data_contains_status(data, "rebased") && data[0]["mode"] == "rebase";
            if !rebased
                && !data_contains_status(data, "fast-forward")
                && !data_contains_status(data, "merged")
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
            if !matches!(pull_status, "fast-forward" | "merged" | "rebased") {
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
        crate::hook_protocol::lifecycle_hook_path_with_repository(
            repo_root,
            hook_name,
            open_repository,
        ),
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
        let _sample = crate::perf::sample("journal:start");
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
        let _sample = crate::perf::sample("journal:finish");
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

pub(crate) fn success_envelope(command: &str, data: &Value, timing_ms: u128) -> String {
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
    let _sample = crate::perf::sample("runtime:write-json");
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

pub(crate) fn error_envelope(
    command: &str,
    error: &str,
    hint: Option<&str>,
    timing_ms: u128,
) -> String {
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
#[test]
fn journal_capture_policy_test() {
    assert_eq!(
        journal_capture_policy("status", false),
        JournalCapturePolicy::Capture
    );
    assert_eq!(
        journal_capture_policy("journal", false),
        JournalCapturePolicy::SkipSelfReferentialJournal
    );
    assert_eq!(
        journal_capture_policy("uninit", false),
        JournalCapturePolicy::SkipOffRampUninit
    );
    assert_eq!(
        journal_capture_policy("remove", true),
        JournalCapturePolicy::SkipReadOnlyRemove
    );
    assert_eq!(
        journal_capture_policy("sidequest", false),
        JournalCapturePolicy::Capture
    );
    assert_eq!(
        journal_capture_policy("not-a-workspace-command", false),
        JournalCapturePolicy::SkipNonWorkspace
    );
}

#[cfg(test)]
mod tests;

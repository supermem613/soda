use super::*;

pub(crate) fn skips_transaction_barrier(command: &str) -> bool {
    matches!(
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
            | "remove"
            | "status"
            | "update"
            | "pull"
            | "push"
            | "sync"
            | "pack"
            | "opened"
            | "shelf"
            | "annotate"
            | "chunks"
            | "materialize"
            | "filelog"
            | "journal"
    )
}

pub(super) enum SidequestCommandFailure {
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

pub(super) fn sidequest_named_target<'a>(verb: &str, args: &'a [String]) -> Option<&'a str> {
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
        if matches!(arg, "-O" | "-p" | "-d" | "-F" | "-l" | "-s" | "-t" | "-i") {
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

pub(super) fn resolve_sidequest_policy_repo(
    verb: &str,
    args: &[String],
    repo_root: &Path,
    registry: Option<&crate::sidequest_registry::SidequestRegistry>,
) -> PathBuf {
    if let Some(name) = sidequest_named_target(verb, args) {
        if let Some(entry) = registry.and_then(|registry| registry.sidequests.get(name)) {
            return PathBuf::from(&entry.repo_root);
        }
    }
    repo_root.to_path_buf()
}

fn dispatch_same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

pub(super) fn add_disabled_state(output: &mut Value) {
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

pub(super) fn merge_disabled_detail(detail_json: &str) -> String {
    let trimmed = detail_json.trim();
    if let Some(inner) = trimmed.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        let inner = inner.trim();
        if !inner.is_empty() {
            return format!("{{{inner},\"enabled\":false}}");
        }
    }
    crate::config::SIDEQUEST_DISABLED_DETAIL.to_owned()
}

pub(super) fn run_sidequest_command(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
    started_at: Instant,
) -> CliOutput {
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
    let needs_preloaded_registry = sidequest_named_target(verb, args).is_some()
        || matches!(
            verb,
            "list" | "status" | "diagnose" | "history" | "inspect" | "review"
        );
    let preloaded_registry = if needs_preloaded_registry {
        crate::sidequest_registry::read_global_sidequests(&home_dir).ok()
    } else {
        None
    };
    let mut prechecked_policy_repo: Option<PathBuf> = None;
    let disabled = if is_known_verb {
        let policy_repo =
            resolve_sidequest_policy_repo(verb, args, repo_root, preloaded_registry.as_ref());
        let matching_common_git_dir = discovered_repository
            .as_ref()
            .filter(|repo| {
                dispatch_same_path(&policy_repo, repo_root)
                    || repo
                        .info()
                        .worktree
                        .as_deref()
                        .is_some_and(|wt| dispatch_same_path(&policy_repo, wt))
            })
            .map(|repo| repo.info().common_git_dir.as_path());
        match crate::config::sidequests_enabled_for_common_git_dir(
            Some(&policy_repo),
            matching_common_git_dir,
            &home_dir,
        ) {
            Ok(enabled) => {
                if enabled {
                    prechecked_policy_repo = Some(policy_repo);
                }
                !enabled
            }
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
            | "review" => crate::sidequest_query::run_with_context(
                args,
                Some(repo_root),
                &home_dir,
                discovered_repository.as_ref(),
                preloaded_registry.as_ref(),
            )
            .map_err(|error| {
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
            }),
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
                crate::sidequest_lifecycle::run_with_context(
                    args,
                    Some(repo_root),
                    &home_dir,
                    discovered_repository,
                    preloaded_registry,
                    prechecked_policy_repo.as_deref(),
                )
                .map_err(|error| match error {
                    crate::sidequest_lifecycle::SidequestLifecycleError::Disabled => {
                        SidequestCommandFailure::Disabled
                    }
                    crate::sidequest_lifecycle::SidequestLifecycleError::InvalidInput(message) => {
                        SidequestCommandFailure::Invalid {
                            message,
                            hint: USAGE_HINT,
                        }
                    }
                    crate::sidequest_lifecycle::SidequestLifecycleError::CheckFailed(error) => {
                        SidequestCommandFailure::CheckFailed(error)
                    }
                    crate::sidequest_lifecycle::SidequestLifecycleError::ReclaimRetained {
                        message,
                        results,
                    } => SidequestCommandFailure::ReclaimRetained { message, results },
                    error => SidequestCommandFailure::Failed(error.to_string()),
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

pub(super) fn run_doctor_command(
    args: &[String],
    repo_root: &Path,
    started_at: Instant,
) -> CliOutput {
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

pub(crate) fn run_config_command(
    args: &[String],
    repo_root: &Path,
    started_at: Instant,
) -> CliOutput {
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

pub(super) const WORKSPACE_COMMANDS: &[&str] = &[
    "change",
    "reword",
    "move",
    "remove",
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

pub(super) const SPECIAL_PUBLIC_COMMANDS: &[&str] = &[
    "help",
    "schema",
    "config",
    "doctor",
    "sidequest",
    "tdiff",
    "vdiff",
];

pub(super) fn is_workspace_command(command: &str) -> bool {
    WORKSPACE_COMMANDS.contains(&command)
}

pub(super) fn is_public_dispatch_command(command: &str) -> bool {
    is_workspace_command(command) || SPECIAL_PUBLIC_COMMANDS.contains(&command)
}

pub(super) fn run_workspace_command(
    command: &str,
    args: &[String],
    repo_root: &Path,
    journal_event_id: Option<&str>,
    hook_journal: &mut Vec<JournalLifecycleHook>,
    discovered_repository: &mut Option<crate::git_engine::GitRepository>,
) -> Result<Value, CliCommandError> {
    if !skips_transaction_barrier(command) {
        let timestamp = timestamp_now()?;
        if matches!(command, "undo" | "redo") {
            // These two can finish an interrupted restore. They check the record themselves.
            crate::workspace_init::cli_workspace_for_history_move(repo_root, timestamp).map(drop)
        } else {
            crate::workspace_init::transaction_barrier(repo_root, timestamp)
        }
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    match command {
        "change" => run_change(args, repo_root),
        "reword" => run_reword(args, repo_root),
        "move" => run_move(args, repo_root, journal_event_id),
        "remove" => run_remove(args, repo_root, journal_event_id),
        "revert" => run_revert(args, repo_root, journal_event_id),
        "undo" => run_history_move(args, repo_root, HistoryDirection::Undo),
        "redo" => run_history_move(args, repo_root, HistoryDirection::Redo),
        "submit" => run_submit(args, repo_root, journal_event_id, hook_journal),
        "unsubmit" => {
            crate::unsubmit::run(args, repo_root, journal_event_id).map_err(|error| match error {
                crate::unsubmit::UnsubmitError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::unsubmit::UnsubmitError::Failed(message) => CliCommandError::Failed(message),
            })
        }
        "assign" => run_assign(args, repo_root),
        "annotate" => crate::annotate::run(args, repo_root).map_err(|error| match error {
            crate::annotate::AnnotateError::Invalid(message) => CliCommandError::Invalid(message),
            crate::annotate::AnnotateError::Failed(message) => CliCommandError::Failed(message),
        }),
        "chunk" => run_chunk(args, repo_root),
        "chunks" => run_chunks(args, repo_root),
        "conflicts" => crate::conflicts::run_with_workspace(args, repo_root, |root, timestamp| {
            crate::workspace_init::cli_workspace(root, timestamp)
                .map(|context| crate::conflicts::ConflictWorkspaceContext {
                    workspace_root: context.store.workspace_root().to_path_buf(),
                    worktree: context.worktree,
                    pending_path: context.store.pending_path(),
                })
                .map_err(|error| error.to_string())
        })
        .map_err(|error| match error {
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
            crate::merge::run_with_repository(
                &[command.to_owned()],
                repo_root,
                discovered_repository.take(),
            )
            .map_err(|error| match error {
                crate::merge::MergeError::Invalid(message) => CliCommandError::Invalid(message),
                crate::merge::MergeError::Failed(message) => CliCommandError::Failed(message),
            })
            .and_then(|value| publish_synced_merge(value, repo_root, hook_journal))
        }
        "merge" => crate::merge::run_with_repository(args, repo_root, discovered_repository.take())
            .map_err(|error| match error {
                crate::merge::MergeError::Invalid(message) => CliCommandError::Invalid(message),
                crate::merge::MergeError::Failed(message) => CliCommandError::Failed(message),
            })
            .and_then(|value| publish_synced_merge(value, repo_root, hook_journal)),
        "describe" => crate::describe::run(args, repo_root).map_err(|error| match error {
            crate::describe::DescribeError::Invalid(message) => CliCommandError::Invalid(message),
            crate::describe::DescribeError::Failed(message) => CliCommandError::Failed(message),
        }),
        "diff" => crate::diff::run(args, repo_root).map_err(|error| match error {
            crate::diff::DiffError::Invalid(message) => CliCommandError::Invalid(message),
            crate::diff::DiffError::Failed(message) => CliCommandError::Failed(message),
        }),
        "pack" | "apply" | "materialize" => crate::dpk_ops::run_with_repository(
            command,
            args,
            repo_root,
            journal_event_id,
            discovered_repository.take(),
        )
        .map_err(|error| match error {
            crate::dpk_ops::DpkOpsError::Invalid(message) => CliCommandError::Invalid(message),
            crate::dpk_ops::DpkOpsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "filelog" => crate::filelog::run(args, repo_root).map_err(|error| match error {
            crate::filelog::FilelogError::Invalid(message) => CliCommandError::Invalid(message),
            crate::filelog::FilelogError::Failed(message) => CliCommandError::Failed(message),
        }),
        "history" => crate::history::run(args, repo_root).map_err(|error| match error {
            crate::history::HistoryError::Invalid(message) => CliCommandError::Invalid(message),
            crate::history::HistoryError::Failed(message) => CliCommandError::Failed(message),
            crate::history::HistoryError::Publication(error) => publication_error(error),
        }),
        "hooks" => crate::hooks::run_hooks(args, repo_root).map_err(|error| match error {
            crate::hooks::HooksCommandError::Invalid(message) => CliCommandError::Invalid(message),
            crate::hooks::HooksCommandError::Failed(message) => CliCommandError::Failed(message),
        }),
        "report" => crate::report::run(args, repo_root).map_err(|error| match error {
            crate::report::ReportError::Invalid(message) => CliCommandError::Invalid(message),
            crate::report::ReportError::Failed(message) => CliCommandError::Failed(message),
        }),
        "recovery" if args.first().is_some_and(|op| op == "shelve") => {
            run_recovery_shelve(&args[1..], repo_root)
        }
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
            crate::files::FilesError::Publication(error) => publication_error(error),
        }),
        "labels" => crate::labels::run(args, repo_root).map_err(|error| match error {
            crate::labels::LabelsError::Invalid(message) => CliCommandError::Invalid(message),
            crate::labels::LabelsError::Failed(message) => CliCommandError::Failed(message),
        }),
        "opened" => run_opened_with_repository(args, repo_root, discovered_repository.take())
            .map(|output| output.value),
        "print" => crate::print::run(args, repo_root).map_err(|error| match error {
            crate::print::PrintError::Invalid(message) => CliCommandError::Invalid(message),
            crate::print::PrintError::Failed(message) => CliCommandError::Failed(message),
        }),
        "shelf" => run_shelf_with_repository(args, repo_root, discovered_repository.take()),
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
        "pull" | "push" | "sync" => crate::remote_sync::run_with_hook_journal_with_repository_slot(
            command,
            args,
            repo_root,
            hook_journal,
            discovered_repository,
            true,
        )
        .map_err(|error| match error {
            crate::remote_sync::RemoteSyncError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::remote_sync::RemoteSyncError::Failed(message) => {
                CliCommandError::Failed(message)
            }
            error @ (crate::remote_sync::RemoteSyncError::Publication(..)
            | crate::remote_sync::RemoteSyncError::Rebase(..)) => publication_error(error),
            crate::remote_sync::RemoteSyncError::SidequestsDisabled => {
                CliCommandError::FailedWithDetail {
                    error: crate::config::SIDEQUEST_DISABLED_MESSAGE.to_owned(),
                    hint: crate::config::SIDEQUEST_DISABLED_HINT,
                    detail: crate::config::SIDEQUEST_DISABLED_DETAIL.to_owned(),
                }
            }
        }),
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

/// Does the push part of a `sd sync` that stopped on conflicts, after `continue` ends the merge.
fn publish_synced_merge(
    mut value: Value,
    repo_root: &Path,
    hook_journal: &mut Vec<JournalLifecycleHook>,
) -> Result<Value, CliCommandError> {
    let Some(receipt) = value.get_mut(0).and_then(Value::as_object_mut) else {
        return Ok(value);
    };
    let Some(remote) = receipt.remove(crate::merge::PUBLISH_REMOTE) else {
        return Ok(value);
    };
    let args = [
        "-R".to_owned(),
        remote.as_str().unwrap_or_default().to_owned(),
    ];
    let pushed = crate::remote_sync::run_with_hook_journal("push", &args, repo_root, hook_journal)
        .map_err(|error| CliCommandError::FailedWithDetail {
            error: format!("the merge is complete, but the push failed: {error}"),
            hint: "Do not run 'sd continue' again. Correct the reason and run 'sd sync'.",
            detail: json!({ "continue": receipt }).to_string(),
        })?;
    receipt.insert("push".to_owned(), pushed[0].clone());
    receipt.insert("published".to_owned(), json!(true));
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::skips_transaction_barrier;

    #[test]
    fn read_only_workspace_commands_skip_transaction_barrier() {
        for command in [
            "status",
            "diff",
            "describe",
            "files",
            "history",
            "labels",
            "print",
            "opened",
            "conflicts",
            "annotate",
            "chunks",
            "materialize",
            "filelog",
            "journal",
        ] {
            assert!(skips_transaction_barrier(command), "{command}");
        }
    }

    #[test]
    fn mutating_workspace_commands_use_transaction_barrier() {
        for command in [
            "assign", "chunk", "move", "revert", "undo", "redo", "stream", "rewind", "clean",
        ] {
            assert!(!skips_transaction_barrier(command), "{command}");
        }
    }
}

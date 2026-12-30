#[cfg(test)]
use super::assign_status::record_test_assign_status_file;
use super::assign_status::{
    ensure_assign_status_snapshot, opened_file_may_be_native_move,
    repo_may_have_deleted_tracked_files, AssignHeadCache, AssignStatusSnapshot,
};
#[cfg(test)]
pub(crate) use super::assign_status::{
    reset_test_assign_full_status_scan_count, reset_test_assign_status_file_count,
    test_assign_full_status_scan_count, test_assign_status_file_count,
};
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) const DEFAULT_JOURNAL_LIMIT: usize = 50;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum JournalQuery {
    List,
    Detail,
    Undoable,
    Redoable,
}

#[derive(Debug)]
pub(super) struct JournalOptions {
    query: JournalQuery,
    event_id: Option<String>,
    limit: usize,
    since: Option<IsoTimestamp>,
    command: Option<String>,
    status: Option<JournalStatus>,
}

#[derive(Debug, Default)]
pub(super) struct JournalOperation {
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

pub(super) fn run_journal(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let options = parse_journal_options(args)?;
    let context = match crate::workspace_init::resolve_diagnostic_repository_context(repo_root) {
        Ok(Some(context)) => context,
        Ok(None) => {
            return Err(CliCommandError::Failed("not a git repository".to_owned()));
        }
        Err(error) => return Err(CliCommandError::Failed(error.to_string())),
    };
    let history = crate::undo::read_history(context.paths.journal_undo_history_path())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let read = crate::journal::read_records(context.paths.journal_dir(), isize::MAX);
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

pub(super) fn parse_journal_options(args: &[String]) -> Result<JournalOptions, CliCommandError> {
    let mut query = JournalQuery::List;
    let mut event_id = None;
    let mut limit = DEFAULT_JOURNAL_LIMIT;
    let mut since = None;
    let mut command = None;
    let mut status = None;
    let usage = "usage: journal [event-id|undoable|redoable] [-m <limit>] [-s <timestamp>] [-v <command>] [-t ok|error]";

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
            "-v" => {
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
pub(super) struct IsoTimestamp(i64);

pub(super) fn invalid_iso_timestamp(value: &str) -> CliCommandError {
    CliCommandError::Invalid(format!("invalid ISO timestamp '{value}'"))
}

pub(super) fn parse_ascii_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_i64, |value, digit| {
        value.checked_mul(10)?.checked_add(i64::from(*digit - b'0'))
    })
}

pub(super) fn parse_recorded_timestamp(value: &str) -> Option<IsoTimestamp> {
    if let Some(timestamp) = parse_iso_timestamp(value) {
        return Some(timestamp);
    }
    if value.as_bytes().iter().all(u8::is_ascii_digit) {
        let millis = value.parse::<i64>().ok()?;
        return Some(IsoTimestamp(millis));
    }
    None
}

pub(super) fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(super) fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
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

pub(super) fn parse_iso_timestamp(value: &str) -> Option<IsoTimestamp> {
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

pub(super) fn journal_operations(records: Vec<JournalRecord>) -> Vec<JournalOperation> {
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

pub(super) fn render_journal_operation(
    operation: JournalOperation,
    undoable: bool,
    redoable: bool,
) -> Value {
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

pub(super) fn journal_status_name(status: &JournalStatus) -> &'static str {
    match status {
        JournalStatus::Ok => "ok",
        JournalStatus::Error => "error",
    }
}

pub(super) fn run_assign(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    run_assign_with_repository(args, repo_root, None)
}

pub(super) fn run_assign_with_repository(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<Value, CliCommandError> {
    let usage = || {
        CliCommandError::Invalid(
            "usage: assign -c <changelist> [-d <text>] [-T <file|->] [-0] [-x] [-i] [files...]"
                .to_owned(),
        )
    };
    let mut target = None;
    let mut description = None;
    let mut path_list_source = None;
    let mut nul_delimited = false;
    let mut default_only = false;
    let mut ignore_unopened = false;
    let mut file_arguments = Vec::new();
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "-c" => target = Some(arguments.next().ok_or_else(usage)?),
            "-d" => description = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "-T" => path_list_source = Some(arguments.next().ok_or_else(usage)?.as_str()),
            "-0" => nul_delimited = true,
            "-x" => default_only = true,
            "-i" => ignore_unopened = true,
            "--" => {
                file_arguments.extend(arguments);
                break;
            }
            flag if flag.starts_with('-') => return Err(usage()),
            _ => file_arguments.push(argument),
        }
    }
    if nul_delimited && path_list_source.is_none() {
        return Err(CliCommandError::Invalid(
            "-0 requires -T <file|->".to_owned(),
        ));
    }
    let target = target.ok_or_else(usage)?;
    if file_arguments.is_empty() && path_list_source.is_none() {
        return Err(usage());
    }
    crate::workspace::validate_changelist_name(target)
        .map_err(|error| CliCommandError::Invalid(error.to_string()))?;
    let context = workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?;
    let _ = crate::config::migrate_legacy_workspace_routing_config_for_doctor(
        &context.repo_root.join(".sd").join("config.json"),
    );
    let mut literal_paths = Vec::new();
    if let Some(source) = path_list_source {
        let raw_paths = crate::cli::path_list::read_path_list(source, nul_delimited, repo_root)
            .map_err(|error| match error {
                crate::cli::path_list::PathListError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::cli::path_list::PathListError::Failed(message) => {
                    CliCommandError::Failed(message)
                }
            })?;
        literal_paths = crate::cli::path_list::resolve_literal_repo_paths(
            &raw_paths,
            &context.repo_root,
            repo_root,
        )
        .map_err(|error| match error {
            crate::cli::path_list::PathListError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::cli::path_list::PathListError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })?;
    }

    let mut state = context
        .store
        .read(timestamp_now()?)
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let mut snapshot: Option<AssignStatusSnapshot> = None;
    let mut may_have_deleted_tracked: Option<bool> = None;
    let mut head_cache = AssignHeadCache::default();
    let batch_timestamp = timestamp_now()?;
    let opened_dir_exists = |relative_dir: &str| {
        let prefix = format!("{}/", normalize_workspace_path(relative_dir));
        state.changelists.values().any(|change| {
            change.files.iter().any(|file| {
                state_relative_path(&context.repo_root, &file.workspace_path).starts_with(&prefix)
            })
        })
    };
    let mut resolved_selectors = Vec::with_capacity(file_arguments.len());
    let mut has_selector_pattern = false;
    for argument in &file_arguments {
        let selector = crate::path_policy::resolve_opened_selector(
            argument,
            &context.repo_root,
            repo_root,
            opened_dir_exists,
        )
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })?;
        has_selector_pattern |= selector.is_pattern();
        resolved_selectors.push((argument.as_str(), selector));
    }

    let mut canonical_paths = Vec::with_capacity(literal_paths.len() + resolved_selectors.len());
    canonical_paths.extend(literal_paths);
    if has_selector_pattern {
        let selectors_only: Vec<_> = resolved_selectors
            .iter()
            .map(|(_, selector)| selector.clone())
            .collect();
        let scope_pathspecs = crate::path_policy::scope_pathspecs_for_selectors(&selectors_only);
        snapshot = Some(AssignStatusSnapshot::capture_scoped(
            &context,
            scope_pathspecs.as_deref(),
        )?);
        let snap = ensure_assign_status_snapshot(&mut snapshot, &context)?;
        let mut all_candidates = BTreeMap::<String, String>::new();
        for change in state.changelists.values() {
            for file in &change.files {
                let path =
                    state_relative_path_preserving_case(&context.repo_root, &file.workspace_path);
                let normalized = normalize_workspace_path(&path);
                all_candidates.entry(normalized).or_insert(path);
            }
        }
        for (normalized, entry) in &snap.entries {
            if normalized == ".sd" || normalized.starts_with(".sd/") {
                continue;
            }
            all_candidates
                .entry(normalized.clone())
                .or_insert_with(|| entry.canonical_path.clone());
        }
        for (raw_argument, selector) in resolved_selectors {
            match selector {
                crate::path_policy::OpenedSelector::Literal(path) => canonical_paths.push(path),
                pattern @ crate::path_policy::OpenedSelector::Pattern(_) => {
                    let mut matched = false;
                    for candidate in all_candidates.values() {
                        if pattern.matches(candidate) {
                            canonical_paths.push(candidate.clone());
                            matched = true;
                        }
                    }
                    if !matched {
                        if ignore_unopened {
                            continue;
                        }
                        return Err(CliCommandError::Invalid(format!(
                            "no opened files match {raw_argument}"
                        )));
                    }
                }
            }
        }
    } else {
        for (_, selector) in resolved_selectors {
            if let crate::path_policy::OpenedSelector::Literal(path) = selector {
                canonical_paths.push(path);
            }
        }
    }

    let mut candidate_paths = Vec::new();
    let mut seen_candidates = HashSet::new();
    for canonical_path in &canonical_paths {
        let requested_path = normalize_workspace_path(canonical_path);
        if seen_candidates.insert(requested_path.clone())
            && opened_entry(&state, &context.repo_root, &requested_path).is_none()
        {
            candidate_paths.push(canonical_path.clone());
        }
    }
    enum AssignTrackedProbe {
        Unmodified,
        Modified {
            blob_oid: git2::Oid,
            file_type: crate::workspace::WorkspaceFileType,
        },
        Deleted {
            blob_oid: git2::Oid,
        },
    }

    let mut tracked_probes = HashMap::<String, AssignTrackedProbe>::new();
    if !candidate_paths.is_empty() && snapshot.is_none() {
        if let Some(head) = context.repository.info().head.as_deref() {
            let head = git2::Oid::from_str(head).map_err(|error| {
                CliCommandError::Failed(format!("could not parse HEAD: {error}"))
            })?;
            let candidate_refs = candidate_paths
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>();
            context
                .repository
                .probe_tracked_regular_worktree_statuses(
                    head,
                    &candidate_refs,
                    |position, outcome| {
                        let probe = match outcome {
                            Some((blob_oid, Some(file_type))) => AssignTrackedProbe::Modified {
                                blob_oid,
                                file_type,
                            },
                            Some((blob_oid, None)) => AssignTrackedProbe::Deleted { blob_oid },
                            None => AssignTrackedProbe::Unmodified,
                        };
                        tracked_probes
                            .insert(normalize_workspace_path(&candidate_paths[position]), probe);
                    },
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        }
    }

    let mut stored_paths = Vec::new();
    let mut files_to_open = Vec::new();
    let mut records = Vec::new();
    for canonical_path in canonical_paths {
        let requested_path = normalize_workspace_path(&canonical_path);
        let opened = opened_entry(&state, &context.repo_root, &requested_path);
        if default_only {
            let depot_path = opened.as_ref().map_or_else(
                || {
                    format!(
                        "//depot/{}",
                        normalize_workspace_path_preserving_case(&canonical_path)
                    )
                },
                |(_, _, depot_path)| depot_path.clone(),
            );
            let owned_by_other_named = state.changelists.iter().any(|(name, change)| {
                name != DEFAULT_CHANGELIST
                    && name != target
                    && (change.files.iter().any(|file| {
                        state_relative_path(&context.repo_root, &file.workspace_path)
                            == requested_path
                    }) || crate::workspace_ops::has_explicit_chunk_owner(
                        &state,
                        &depot_path,
                        name,
                    ))
            });
            if owned_by_other_named {
                continue;
            }
        }
        let native_move = if opened.is_some() {
            if opened_file_may_be_native_move(&state, &context.repo_root, &requested_path)
                && (snapshot.is_some()
                    || repo_may_have_deleted_tracked_files(&mut may_have_deleted_tracked, &context))
            {
                let snap = ensure_assign_status_snapshot(&mut snapshot, &context)?;
                snap.native_moves.get(&requested_path).cloned()
            } else {
                None
            }
        } else if snapshot.is_none() {
            match tracked_probes.get(&requested_path) {
                Some(AssignTrackedProbe::Modified {
                    blob_oid,
                    file_type,
                }) => {
                    let opened = OpenedFile {
                        workspace_path: canonical_path.clone(),
                        depot_path: format!(
                            "//depot/{}",
                            normalize_workspace_path_preserving_case(&canonical_path)
                        ),
                        action: "edit".to_owned(),
                        file_type: file_type.as_str().to_owned(),
                        have_rev: blob_oid.to_string(),
                        opened_at: batch_timestamp.clone(),
                        auto: Some(true),
                        moved_from: None,
                    };
                    crate::workspace_ops::open_file(
                        &mut state,
                        DEFAULT_CHANGELIST,
                        opened.clone(),
                        &batch_timestamp,
                    )
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    files_to_open.push(opened);
                    None
                }
                Some(AssignTrackedProbe::Deleted { blob_oid }) => {
                    let opened = OpenedFile {
                        workspace_path: canonical_path.clone(),
                        depot_path: format!(
                            "//depot/{}",
                            normalize_workspace_path_preserving_case(&canonical_path)
                        ),
                        action: "delete".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: blob_oid.to_string(),
                        opened_at: batch_timestamp.clone(),
                        auto: Some(true),
                        moved_from: None,
                    };
                    crate::workspace_ops::open_file(
                        &mut state,
                        DEFAULT_CHANGELIST,
                        opened.clone(),
                        &batch_timestamp,
                    )
                    .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    files_to_open.push(opened);
                    None
                }
                Some(AssignTrackedProbe::Unmodified) => None,
                None => {
                    let (opened, native_move) = prepare_auto_open_for_assign(
                        &context,
                        &mut snapshot,
                        &mut may_have_deleted_tracked,
                        &mut head_cache,
                        &canonical_path,
                        &batch_timestamp,
                    )?;
                    if let Some(opened) = opened {
                        crate::workspace_ops::open_file(
                            &mut state,
                            DEFAULT_CHANGELIST,
                            opened.clone(),
                            &batch_timestamp,
                        )
                        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        files_to_open.push(opened);
                    }
                    native_move
                }
            }
        } else {
            let (opened, native_move) = prepare_auto_open_for_assign(
                &context,
                &mut snapshot,
                &mut may_have_deleted_tracked,
                &mut head_cache,
                &canonical_path,
                &batch_timestamp,
            )?;
            if let Some(opened) = opened {
                crate::workspace_ops::open_file(
                    &mut state,
                    DEFAULT_CHANGELIST,
                    opened.clone(),
                    &batch_timestamp,
                )
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                files_to_open.push(opened);
            }
            native_move
        };
        let Some((mut source, stored_path, _depot_path)) =
            opened_entry(&state, &context.repo_root, &requested_path)
        else {
            if ignore_unopened {
                continue;
            }
            return Err(CliCommandError::Invalid(format!(
                "file is not opened: {requested_path}"
            )));
        };

        if let Some(old_path) = native_move {
            let old_normalized = normalize_workspace_path(&old_path);
            let explicit_move = state.changelists.values().any(|change| {
                change.files.iter().any(|file| {
                    file.action == "move"
                        && file.moved_from.as_deref().is_some_and(|from| {
                            normalize_workspace_path(from) == old_normalized
                                && normalize_workspace_path(&file.workspace_path) == requested_path
                        })
                })
            });
            if !explicit_move {
                let explicitly_owned_elsewhere = state.changelists.iter().any(|(name, change)| {
                    name != DEFAULT_CHANGELIST
                        && name != target
                        && change.files.iter().any(|file| {
                            normalize_workspace_path(&file.workspace_path) == old_normalized
                                || file.moved_from.as_deref().is_some_and(|from| {
                                    normalize_workspace_path(from) == old_normalized
                                })
                        })
                });
                if !explicitly_owned_elsewhere {
                    let source_opened = state.changelists.values().any(|change| {
                        change.files.iter().any(|file| {
                            normalize_workspace_path(&file.workspace_path) == old_normalized
                                || file.moved_from.as_deref().is_some_and(|from| {
                                    normalize_workspace_path(from) == old_normalized
                                })
                        })
                    });
                    if !source_opened {
                        let (opened, _) = prepare_auto_open_for_assign(
                            &context,
                            &mut snapshot,
                            &mut may_have_deleted_tracked,
                            &mut head_cache,
                            &old_path,
                            &batch_timestamp,
                        )?;
                        if let Some(opened) = opened {
                            crate::workspace_ops::open_file(
                                &mut state,
                                DEFAULT_CHANGELIST,
                                opened.clone(),
                                &batch_timestamp,
                            )
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                            files_to_open.push(opened);
                        }
                    }
                    if let Some((_source, source_stored_path, _depot_path)) =
                        opened_entry(&state, &context.repo_root, &old_normalized)
                    {
                        if !stored_paths.contains(&source_stored_path) {
                            stored_paths.push(source_stored_path);
                        }
                    }
                }
            }
        }
        if stored_paths.contains(&stored_path) {
            continue;
        }
        stored_paths.push(stored_path.clone());
        if source == *target {
            if let Some((name, _)) = state.changelists.iter().find(|(name, change)| {
                *name != target
                    && change.files.iter().any(|file| {
                        state_relative_path(&context.repo_root, &file.workspace_path)
                            == requested_path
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
                    state_relative_path(&context.repo_root, &file.workspace_path) == requested_path
                })
                .count()
        });
        let action = if source == *target && target_rows == 1 {
            "already"
        } else {
            "assigned"
        };
        let returned_path = state_relative_path_preserving_case(&context.repo_root, &stored_path);
        let mut record = serde_json::Map::new();
        record.insert("path".to_owned(), json!(returned_path));
        record.insert("action".to_owned(), json!(action));
        record.insert("cl".to_owned(), json!(target));
        if source != *target {
            record.insert("from".to_owned(), json!(source));
        }
        records.push(Value::Object(record));
    }
    if files_to_open.is_empty() && stored_paths.is_empty() {
        return Ok(Value::Array(records));
    }
    context
        .store
        .open_and_assign_files_with_description_with_repository(
            &context.repository,
            &files_to_open,
            &stored_paths,
            target,
            description,
            &timestamp_now()?,
        )
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    Ok(Value::Array(records))
}

pub(super) fn auto_open_for_assign<'repo>(
    context: &'repo WorkspaceContext,
    requested_path: &str,
) -> Result<(), CliCommandError> {
    let mut snapshot: Option<AssignStatusSnapshot> = None;
    let mut may_have_deleted_tracked: Option<bool> = None;
    let mut head_cache = AssignHeadCache::<'repo>::default();
    let timestamp = timestamp_now()?;
    let (opened, _) = prepare_auto_open_for_assign(
        context,
        &mut snapshot,
        &mut may_have_deleted_tracked,
        &mut head_cache,
        requested_path,
        &timestamp,
    )?;
    if let Some(opened) = opened {
        context
            .store
            .open_file(DEFAULT_CHANGELIST, opened, &timestamp)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    Ok(())
}

fn uninspectable_path_error(
    context: &WorkspaceContext,
    requested_path: &str,
    error: &git2::Error,
) -> CliCommandError {
    let nested = Path::new(requested_path)
        .ancestors()
        .filter(|ancestor| !ancestor.as_os_str().is_empty())
        .find(|ancestor| context.repo_root.join(ancestor).join(".git").exists());
    CliCommandError::Failed(match nested {
        Some(nested) => format!(
            "cannot open {requested_path}: {}/ is a separate Git repository",
            nested.display().to_string().replace('\\', "/")
        ),
        None => format!("could not inspect {requested_path}: {error}"),
    })
}

fn prepare_auto_open_for_assign<'repo>(
    context: &'repo WorkspaceContext,
    snapshot: &mut Option<AssignStatusSnapshot>,
    may_have_deleted_tracked: &mut Option<bool>,
    head_cache: &mut AssignHeadCache<'repo>,
    requested_path: &str,
    timestamp: &str,
) -> Result<(Option<OpenedFile>, Option<String>), CliCommandError> {
    let requested_normalized = normalize_workspace_path(requested_path);
    let (status, canonical_requested, moved_from, native_move) =
        if let Some(snap) = snapshot.as_ref() {
            if let Some(entry) = snap.entries.get(&requested_normalized) {
                (
                    entry.status,
                    entry.canonical_path.clone(),
                    entry.moved_from.clone(),
                    snap.native_moves.get(&requested_normalized).cloned(),
                )
            } else {
                #[cfg(test)]
                record_test_assign_status_file();
                let status_file_status = context
                    .repository
                    .native_repository()
                    .status_file(Path::new(requested_path))
                    .map_err(|error| uninspectable_path_error(context, requested_path, &error))?;
                if status_file_status.is_empty() {
                    return Ok((None, None));
                }
                if status_file_status.intersects(Status::WT_NEW | Status::INDEX_NEW)
                    && repo_may_have_deleted_tracked_files(may_have_deleted_tracked, context)
                {
                    let snap = ensure_assign_status_snapshot(snapshot, context)?;
                    if let Some(entry) = snap.entries.get(&requested_normalized) {
                        (
                            entry.status,
                            entry.canonical_path.clone(),
                            entry.moved_from.clone(),
                            snap.native_moves.get(&requested_normalized).cloned(),
                        )
                    } else {
                        (
                            status_file_status,
                            normalize_workspace_path_preserving_case(requested_path),
                            None,
                            snap.native_moves.get(&requested_normalized).cloned(),
                        )
                    }
                } else {
                    (
                        status_file_status,
                        normalize_workspace_path_preserving_case(requested_path),
                        None,
                        snap.native_moves.get(&requested_normalized).cloned(),
                    )
                }
            }
        } else {
            #[cfg(test)]
            record_test_assign_status_file();
            let status_file_status = context
                .repository
                .native_repository()
                .status_file(Path::new(requested_path))
                .map_err(|error| uninspectable_path_error(context, requested_path, &error))?;
            if status_file_status.is_empty() {
                return Ok((None, None));
            }
            if status_file_status.intersects(Status::WT_NEW | Status::INDEX_NEW)
                && repo_may_have_deleted_tracked_files(may_have_deleted_tracked, context)
            {
                let snap = ensure_assign_status_snapshot(snapshot, context)?;
                if let Some(entry) = snap.entries.get(&requested_normalized) {
                    (
                        entry.status,
                        entry.canonical_path.clone(),
                        entry.moved_from.clone(),
                        snap.native_moves.get(&requested_normalized).cloned(),
                    )
                } else {
                    (
                        status_file_status,
                        normalize_workspace_path_preserving_case(requested_path),
                        None,
                        snap.native_moves.get(&requested_normalized).cloned(),
                    )
                }
            } else {
                (
                    status_file_status,
                    normalize_workspace_path_preserving_case(requested_path),
                    None,
                    None,
                )
            }
        };
    let action = if status.intersects(Status::INDEX_RENAMED | Status::WT_RENAMED) {
        "move"
    } else if status.intersects(Status::INDEX_NEW | Status::WT_NEW) {
        "add"
    } else if status.intersects(Status::INDEX_DELETED | Status::WT_DELETED) {
        "delete"
    } else {
        "edit"
    };
    let file_type = if action == "delete" {
        "text".to_owned()
    } else {
        classify_workspace_file(context.repo_root.join(&canonical_requested))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?
            .as_str()
            .to_owned()
    };
    let (workspace_path, have_rev) = if action == "move" || action == "add" {
        (canonical_requested.clone(), "0".to_owned())
    } else {
        match head_cache.lookup_blob(context, requested_path, &canonical_requested)? {
            Some(oid) => (canonical_requested.clone(), oid.to_string()),
            None => {
                return Err(CliCommandError::Failed(format!(
                    "HEAD has no file matching '{requested_path}'"
                )));
            }
        }
    };
    let depot_path = format!(
        "//depot/{}",
        normalize_workspace_path_preserving_case(&workspace_path)
    );
    let opened = OpenedFile {
        workspace_path,
        depot_path,
        action: action.to_owned(),
        file_type,
        have_rev,
        opened_at: timestamp.to_owned(),
        auto: Some(true),
        moved_from,
    };
    Ok((Some(opened), native_move))
}

pub(super) fn parse_chunk_spec(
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
    Ok((
        repo_relative_argument_preserving_case(repo_root, file)?,
        start,
        end,
    ))
}

pub(super) fn chunk_intersects(view: &ChunkView, start: usize, end: usize) -> bool {
    let view_end = view.worktree_start + view.worktree_lines.max(1) - 1;
    view.worktree_start <= end && start <= view_end
}

pub(super) fn run_chunk(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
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

pub(super) fn run_chunk_with_source(
    args: &[String],
    repo_root: &Path,
    source: Option<&str>,
) -> Result<Value, CliCommandError> {
    let (unassign, target, spec) = match args {
        [flag, target, spec] if flag == "-c" => (false, Some(target.as_str()), spec.as_str()),
        [flag, spec] if flag == "-u" => (true, None, spec.as_str()),
        _ => {
            return Err(CliCommandError::Invalid(
                "usage: chunk -c <changelist> <file>:<start>-<end> | chunk -u <file>:<start>-<end>"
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
    if source.is_none() && find_opened_file(&state, &requested_path).is_none() {
        auto_open_for_assign(&context, &requested_path)?;
        state = context
            .store
            .read(timestamp_now()?)
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    }
    let opened = state
        .changelists
        .values()
        .flat_map(|changelist| changelist.files.iter())
        .find(|file| {
            normalize_workspace_path(&file.workspace_path)
                == normalize_workspace_path(&requested_path)
        });
    let Some(_) = opened else {
        return Err(CliCommandError::Invalid(format!(
            "file is not opened: {requested_path}"
        )));
    };
    let depot_path = opened
        .map(|file| file.depot_path.clone())
        .unwrap_or_else(|| format!("//depot/{requested_path}"));
    let fallback_cl = crate::workspace_ops::whole_file_fallback_cl(&state, &depot_path).to_owned();
    let head_lookup_path = opened
        .map(|file| state_relative_path_preserving_case(repo_root, file.head_workspace_path()))
        .unwrap_or_else(|| requested_path.clone());
    let work_lookup_path = opened
        .map(|file| state_relative_path_preserving_case(repo_root, &file.workspace_path))
        .unwrap_or_else(|| requested_path.clone());
    let mut head = context
        .repository
        .read_head_worktree_form(Path::new(&head_lookup_path))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if cfg!(windows) && head.is_none() {
        let folded = normalize_workspace_path(&requested_path);
        if let Ok(commit) = context.repository.head_commit() {
            if let Ok(entries) = context.repository.list_tree(commit) {
                let mut matches = entries.into_iter().filter(|entry| {
                    entry.kind == Some(git2::ObjectType::Blob)
                        && normalize_workspace_path(&entry.path) == folded
                });
                let entry = matches.next();
                if entry.is_some() && matches.next().is_none() {
                    if let Some(entry) = entry {
                        head = context
                            .repository
                            .read_head_worktree_form(Path::new(&entry.path))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    }
                }
            }
        }
    }
    let head = head.ok_or_else(|| {
        CliCommandError::Invalid(format!(
            "{requested_path} has no HEAD version; chunk assignment needs an existing text file"
        ))
    })?;
    let mut work_lookup_path = work_lookup_path;
    let mut work = context
        .repository
        .read_worktree_bytes(Path::new(&work_lookup_path))
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    if cfg!(windows) && work.is_none() {
        let folded = normalize_workspace_path(&requested_path);
        if let Ok(commit) = context.repository.head_commit() {
            if let Ok(entries) = context.repository.list_tree(commit) {
                let mut matches = entries.into_iter().filter(|entry| {
                    entry.kind == Some(git2::ObjectType::Blob)
                        && normalize_workspace_path(&entry.path) == folded
                });
                let entry = matches.next();
                if entry.is_some() && matches.next().is_none() {
                    if let Some(entry) = entry {
                        work_lookup_path = entry.path;
                        work = context
                            .repository
                            .read_worktree_bytes(Path::new(&work_lookup_path))
                            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                    }
                }
            }
        }
    }
    let work = work.ok_or_else(|| {
        CliCommandError::Invalid(format!("{requested_path} does not exist in the worktree"))
    })?;
    let views =
        crate::workspace_ops::chunks_for_file(&state, &depot_path, &head, &work, &fallback_cl);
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
                        fallback_cl: &fallback_cl,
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

pub(super) fn run_chunks(args: &[String], repo_root: &Path) -> Result<Value, CliCommandError> {
    let mut raw_filters = Vec::new();
    let mut after_double_dash = false;
    for argument in args {
        if !after_double_dash && argument == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && argument.starts_with('-') {
            return Err(CliCommandError::Invalid(
                "usage: chunks [<path>...]".to_owned(),
            ));
        }
        raw_filters.push(argument.as_str());
    }
    let context = workspace_context(repo_root)?;
    let timestamp = timestamp_now()?;
    let mut state = context
        .store
        .read(timestamp.clone())
        .map_err(|error| CliCommandError::Failed(error.to_string()))?;
    let pre_scope_pathspecs = if raw_filters.is_empty() {
        None
    } else {
        let pending_dir_exists = |relative_dir: &str| {
            let prefix = format!("{}/", normalize_workspace_path(relative_dir));
            state.changelists.values().any(|change| {
                change.files.iter().any(|file| {
                    state_relative_path(&context.repo_root, &file.workspace_path)
                        .starts_with(&prefix)
                })
            })
        };
        let mut pre_selectors = Vec::with_capacity(raw_filters.len());
        for raw_filter in &raw_filters {
            pre_selectors.push(
                crate::path_policy::resolve_opened_selector(
                    raw_filter,
                    &context.repo_root,
                    repo_root,
                    pending_dir_exists,
                )
                .map_err(|error| match error {
                    crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                        CliCommandError::Failed(message)
                    }
                })?,
            );
        }
        crate::path_policy::scope_pathspecs_for_selectors(&pre_selectors)
    };
    reconcile_auto_discovered_files_scoped(
        &context,
        &mut state,
        &timestamp,
        pre_scope_pathspecs.as_deref(),
    )?;
    let mut files = BTreeMap::new();
    for changelist in state.changelists.values() {
        for file in &changelist.files {
            if matches!(file.action.as_str(), "edit" | "move") && file.file_type == "text" {
                let path =
                    state_relative_path_preserving_case(&context.repo_root, &file.workspace_path);
                let normalized = normalize_workspace_path(&path);
                let depot_path = state
                    .changelists
                    .values()
                    .flat_map(|changelist| changelist.files.iter())
                    .find(|opened| normalize_workspace_path(&opened.workspace_path) == normalized)
                    .map(|opened| opened.depot_path.clone())
                    .unwrap_or_else(|| format!("//depot/{path}"));
                files
                    .entry(normalized)
                    .or_insert_with(|| (path, depot_path, file.clone()));
            }
        }
    }
    let opened_dir_exists = |relative_dir: &str| {
        let prefix = format!("{}/", normalize_workspace_path(relative_dir));
        state.changelists.values().any(|change| {
            change.files.iter().any(|file| {
                state_relative_path(&context.repo_root, &file.workspace_path).starts_with(&prefix)
            })
        })
    };
    let mut filters = Vec::with_capacity(raw_filters.len());
    for raw_filter in &raw_filters {
        let selector = crate::path_policy::resolve_opened_selector(
            raw_filter,
            &context.repo_root,
            repo_root,
            opened_dir_exists,
        )
        .map_err(|error| match error {
            crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                CliCommandError::Invalid(message)
            }
            crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                CliCommandError::Failed(message)
            }
        })?;
        if !files.values().any(|(path, _, _)| selector.matches(path)) {
            return Err(CliCommandError::Invalid(format!(
                "no opened files match {raw_filter}"
            )));
        }
        filters.push(selector);
    }

    let mut records = Vec::new();
    for (_normalized, (path, depot_path, file)) in files {
        if !filters.is_empty() && !filters.iter().any(|selector| selector.matches(&path)) {
            continue;
        }
        let mut head_path =
            state_relative_path_preserving_case(&context.repo_root, file.head_workspace_path());
        let mut head = context
            .repository
            .read_head_worktree_form(Path::new(&head_path))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        if cfg!(windows) && head.is_none() {
            let folded = normalize_workspace_path(&path);
            if let Ok(commit) = context.repository.head_commit() {
                if let Ok(entries) = context.repository.list_tree(commit) {
                    let mut matches = entries.into_iter().filter(|entry| {
                        entry.kind == Some(git2::ObjectType::Blob)
                            && normalize_workspace_path(&entry.path) == folded
                    });
                    let entry = matches.next();
                    if entry.is_some() && matches.next().is_none() {
                        if let Some(entry) = entry {
                            head_path = entry.path;
                            head = context
                                .repository
                                .read_head_worktree_form(Path::new(&head_path))
                                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
                        }
                    }
                }
            }
        }
        let Some(head) = head else {
            continue;
        };
        let mut work_path = path.clone();
        let mut work = context
            .repository
            .read_worktree_bytes(Path::new(&work_path))
            .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        if cfg!(windows) && work.is_none() {
            work_path = head_path;
            work = context
                .repository
                .read_worktree_bytes(Path::new(&work_path))
                .map_err(|error| CliCommandError::Failed(error.to_string()))?;
        }
        let Some(work) = work else {
            continue;
        };
        let fallback_cl =
            crate::workspace_ops::whole_file_fallback_cl(&state, &depot_path).to_owned();
        for view in
            crate::workspace_ops::chunks_for_file(&state, &depot_path, &head, &work, &fallback_cl)
        {
            records.push(chunk_record(&path, &view));
        }
    }
    Ok(Value::Array(records))
}

pub(super) fn chunk_record(path: &str, view: &ChunkView) -> Value {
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

pub(super) fn opened_workspace_type(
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

pub(super) struct OpenedRunOutput {
    pub(super) value: Value,
    pub(super) has_staged_or_conflicted: bool,
    pub(super) repository: GitRepository,
}

pub(super) fn run_opened_with_repository(
    args: &[String],
    repo_root: &Path,
    discovered_repository: Option<GitRepository>,
) -> Result<OpenedRunOutput, CliCommandError> {
    let usage =
        || CliCommandError::Invalid("usage: opened [-c <changelist>] [-a] [path]".to_owned());
    let mut changelist = None;
    let mut raw_filter = None;
    let mut index = 0;
    let mut after_double_dash = false;
    while index < args.len() {
        let argument = args[index].as_str();
        if !after_double_dash {
            match argument {
                "-a" => {
                    index += 1;
                    continue;
                }
                "-c" => {
                    index += 1;
                    let Some(name) = args.get(index) else {
                        return Err(usage());
                    };
                    changelist = Some(name.as_str());
                    index += 1;
                    continue;
                }
                "--" => {
                    after_double_dash = true;
                    index += 1;
                    continue;
                }
                flag if flag.starts_with('-') => return Err(usage()),
                _ => {}
            }
        }
        if raw_filter.is_some() {
            return Err(usage());
        }
        raw_filter = Some(argument);
        index += 1;
    }
    let context = workspace_context_with_repository_and_barrier(repo_root, discovered_repository)?;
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
    let workspace =
        crate::workspace_paths::WorkspacePaths::new(context.store.workspace_root().to_path_buf());
    let pre_scope_pathspecs = match raw_filter {
        Some(raw) => {
            let pending_dir_exists = |relative_dir: &str| {
                let prefix = format!("{}/", normalize_workspace_path(relative_dir));
                state.changelists.values().any(|change| {
                    change.files.iter().any(|file| {
                        state_relative_path(&context.repo_root, &file.workspace_path)
                            .starts_with(&prefix)
                    })
                })
            };
            let pre_selector = crate::path_policy::resolve_opened_filter_selector(
                raw,
                &context.repo_root,
                repo_root,
                pending_dir_exists,
            )
            .map_err(|error| match error {
                crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                    CliCommandError::Invalid(message)
                }
                crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                    CliCommandError::Failed(message)
                }
            })?;
            pre_selector.scope_pathspec().map(|spec| vec![spec])
        }
        None => None,
    };
    let opened_status = crate::status::read_opened_status_scoped(
        &context.repository,
        &state,
        &workspace,
        &context.worktree,
        pre_scope_pathspecs.as_deref(),
    )
    .map_err(|error| match error {
        crate::status::StatusError::Invalid(message) => CliCommandError::Invalid(message),
        crate::status::StatusError::Failed(message) => CliCommandError::Failed(message),
    })?;
    let path_filter = match raw_filter {
        Some(raw) => {
            let opened_dir_exists = |relative_dir: &str| {
                let prefix = format!("{}/", normalize_workspace_path(relative_dir));
                state.changelists.values().any(|change| {
                    change.files.iter().any(|file| {
                        state_relative_path(&context.repo_root, &file.workspace_path)
                            .starts_with(&prefix)
                    })
                }) || opened_status.files.iter().any(|file| {
                    file["path"]
                        .as_str()
                        .is_some_and(|path| normalize_workspace_path(path).starts_with(&prefix))
                })
            };
            Some(
                crate::path_policy::resolve_opened_filter_selector(
                    raw,
                    &context.repo_root,
                    repo_root,
                    opened_dir_exists,
                )
                .map_err(|error| match error {
                    crate::path_policy::RepoRelativeLiteralError::Invalid(message) => {
                        CliCommandError::Invalid(message)
                    }
                    crate::path_policy::RepoRelativeLiteralError::Failed(message) => {
                        CliCommandError::Failed(message)
                    }
                })?,
            )
        }
        None => None,
    };
    let mut status_index_by_normalized =
        std::collections::HashMap::with_capacity(opened_status.files.len());
    for (index, status_file) in opened_status.files.iter().enumerate() {
        if let Some(status_path) = status_file["path"].as_str() {
            status_index_by_normalized
                .entry(normalize_workspace_path(status_path))
                .or_insert(index);
        }
    }
    let mut files_by_cl: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut pending_paths = BTreeSet::new();
    for (name, value) in &state.changelists {
        for file in &value.files {
            let is_untrack = file.action == crate::remove_ops::UNTRACK_ACTION;
            let canonical_path =
                state_relative_path_preserving_case(&context.repo_root, &file.workspace_path);
            let normalized_path = state_relative_path(&context.repo_root, &file.workspace_path);
            pending_paths.insert(normalized_path.clone());
            let status_match = status_index_by_normalized
                .get(&normalized_path)
                .and_then(|&index| opened_status.files.get(index));
            let path = status_match
                .and_then(|status_file| status_file["path"].as_str())
                .unwrap_or(&canonical_path);
            let moved_from_path = file.moved_from.as_deref().map(|moved_from| {
                normalize_workspace_path_preserving_case(&git_relative_path(
                    &context.repo_root,
                    moved_from,
                ))
            });
            if path_filter.as_ref().is_some_and(|selector| {
                !selector.matches(path)
                    && !moved_from_path
                        .as_deref()
                        .is_some_and(|old_path| selector.matches(old_path))
            }) {
                continue;
            }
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
            let action = if is_untrack {
                "delete"
            } else {
                status_match
                    .and_then(|file| file["action"].as_str())
                    .unwrap_or(&file.action)
            };
            let file_type =
                opened_workspace_type(&context.repo_root, action, path, &file.file_type)?;
            let mut record = serde_json::Map::new();
            record.insert("path".to_owned(), json!(path));
            if let Some(old_path) = moved_from_path {
                record.insert("oldPath".to_owned(), json!(old_path));
            }
            record.insert("cl".to_owned(), json!(name));
            record.insert(
                "rev".to_owned(),
                json!(if action == "add" { "1" } else { "head" }),
            );
            record.insert("action".to_owned(), json!(action));
            if is_untrack {
                record.insert("keepLocal".to_owned(), json!(true));
            }
            record.insert("type".to_owned(), json!(file_type));
            files_by_cl
                .entry(name.clone())
                .or_default()
                .push(Value::Object(record));
        }
    }
    for file in opened_status.files {
        if file["path"]
            .as_str()
            .is_some_and(|path| pending_paths.contains(&normalize_workspace_path(path)))
        {
            continue;
        }
        let file_changelist = file["cl"].as_str().unwrap_or(DEFAULT_CHANGELIST);
        if changelist.is_some_and(|name| name != file_changelist) {
            continue;
        }
        let action = file["action"].as_str().unwrap_or_default();
        let path = file["path"].as_str().unwrap_or("");
        if path_filter.as_ref().is_some_and(|selector| {
            !selector.matches(path)
                && !file["oldPath"]
                    .as_str()
                    .is_some_and(|old_path| selector.matches(old_path))
        }) {
            continue;
        }
        let file_type = opened_workspace_type(
            &context.repo_root,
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
        let mut record = json!({
            "path": file["path"],
            "cl": file_changelist,
            "rev": if action == "add" { "1" } else { "head" },
            "action": action,
            "type": file_type,
        });
        if let Some(old_path) = file["oldPath"].as_str() {
            record["oldPath"] = json!(old_path);
        }
        files_by_cl
            .entry(file_changelist.to_owned())
            .or_default()
            .push(record);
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
    Ok(OpenedRunOutput {
        value: json!({
            "changelists": changelists,
            "conflicts": opened_status.conflicts,
            "diagnostics": opened_status.diagnostics,
        }),
        has_staged_or_conflicted: opened_status.has_staged_or_conflicted,
        repository: context.repository,
    })
}

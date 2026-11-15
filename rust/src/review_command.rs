use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::review_sessions::{
    acquire_review_writer_guard, classify_native_ownership, current_timestamp,
    list_review_sessions, read_review_session, read_review_session_structure, repo_workspace_dir,
    NativeOwnership, ReviewSessionError, ReviewSessionSnapshot, ReviewSessionStatus,
};
use crate::task_journal::threads::{
    abandon_review_task, claim_review_task, list_review_tasks, normalize_review_task_anchor,
    post_review_task, release_review_task, reply_review_task, resolve_review_task,
    ClaimReviewTaskInput, ListReviewTasksInput, PostReviewTaskInput, ReviewTask, ReviewTaskState,
    ReviewThreadError, TaskMutationInput,
};

const USAGE: &str =
    "usage: review [list|show|inbox|note|navigate|claim|release|reply|resolve|abandon]";
const SUBCOMMAND_HINT: &str =
    "Use: sd review list | show | inbox | note | navigate | claim | release | reply | resolve | abandon | mcp";
pub(crate) const REVIEW_NAVIGATION_TIMEOUT: Duration = Duration::from_millis(750);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewNavigationTarget {
    file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hunk_id: Option<String>,
}

#[derive(Debug)]
pub enum ReviewCommandError {
    Invalid(String),
    InvalidSubcommand { message: String, hint: &'static str },
    Failed(String),
}

#[derive(Default)]
struct ReviewOptions {
    file: Option<String>,
    patch: bool,
    session: Option<String>,
    state: Option<String>,
    message: Option<String>,
    if_match: Option<String>,
    actor: Option<String>,
    line: Option<String>,
    hunk: Option<String>,
    source_id: Option<String>,
    generation: Option<String>,
}

struct ParsedReviewArgs {
    verb: String,
    target: Option<String>,
    options: ReviewOptions,
}

pub fn run(args: &[String], repo_root: &Path) -> Result<Value, ReviewCommandError> {
    let parsed = parse_args(args)?;
    let workspace_dir = repo_workspace_dir(repo_root).map_err(session_failure)?;
    execute(parsed, &workspace_dir)
}

fn parse_args(args: &[String]) -> Result<ParsedReviewArgs, ReviewCommandError> {
    let mut positionals = Vec::new();
    let mut options = ReviewOptions::default();
    let mut index = 0;
    while index < args.len() {
        let argument = &args[index];
        if !argument.starts_with('-') || argument == "-" {
            positionals.push(argument.clone());
            index += 1;
            continue;
        }
        match argument.as_str() {
            "-p" | "--patch" => options.patch = true,
            "-f" | "--file" => options.file = Some(option_value(args, &mut index, "-f")?),
            "-s" | "--session" => options.session = Some(option_value(args, &mut index, "-s")?),
            "-t" | "--state" => options.state = Some(option_value(args, &mut index, "-t")?),
            "-m" | "--message" => options.message = Some(option_value(args, &mut index, "-m")?),
            "-r" | "--if-match" => options.if_match = Some(option_value(args, &mut index, "-r")?),
            "-a" | "--actor" => options.actor = Some(option_value(args, &mut index, "-a")?),
            "-l" | "--line" => options.line = Some(option_value(args, &mut index, "-l")?),
            "-k" | "--hunk" => options.hunk = Some(option_value(args, &mut index, "-k")?),
            "-i" => options.source_id = Some(option_value(args, &mut index, "-i")?),
            "-g" => options.generation = Some(option_value(args, &mut index, "-g")?),
            "-h" | "--help" => return Err(ReviewCommandError::Invalid(USAGE.to_owned())),
            _ => {
                return Err(ReviewCommandError::Invalid(format!(
                    "unknown review option '{argument}'"
                )))
            }
        }
        index += 1;
    }

    if positionals.len() > 2 {
        return Err(ReviewCommandError::Invalid(USAGE.to_owned()));
    }
    let verb = positionals
        .first()
        .map(|value| value.to_ascii_lowercase())
        .unwrap_or_else(|| "list".to_owned());
    let target = positionals.get(1).cloned();
    Ok(ParsedReviewArgs {
        verb,
        target,
        options,
    })
}

fn option_value(
    args: &[String],
    index: &mut usize,
    option: &str,
) -> Result<String, ReviewCommandError> {
    *index += 1;
    args.get(*index).cloned().ok_or_else(|| {
        ReviewCommandError::Invalid(format!("review option {option} requires a value"))
    })
}

fn execute(parsed: ParsedReviewArgs, workspace_dir: &Path) -> Result<Value, ReviewCommandError> {
    let ParsedReviewArgs {
        verb,
        target,
        options,
    } = parsed;
    match verb.as_str() {
        "list" => run_list(workspace_dir),
        "show" => {
            let session_id = resolve_session_id(
                workspace_dir,
                options.session.as_deref().or(target.as_deref()),
            )?;
            if let Some(file) = options.file.as_deref() {
                let session = require_session(workspace_dir, &session_id)?;
                if session.runtime.as_ref().is_some_and(|runtime| {
                    runtime.kind == crate::review_sessions::ReviewRuntimeKind::NativeViewer
                }) {
                    let mut query = url::form_urlencoded::Serializer::new(String::new());
                    query
                        .append_pair("projection", "hunks")
                        .append_pair("file", file);
                    if let Some(source) = options.source_id.as_deref() {
                        query.append_pair("sourceId", source);
                    }
                    return native_control_request(
                        &session,
                        &format!("/file?{}", query.finish()),
                        None,
                    );
                }
            }
            run_show(
                workspace_dir,
                &session_id,
                options.file.as_deref(),
                options.patch,
            )
        }
        "inbox" => {
            let session_id = resolve_session_id(
                workspace_dir,
                options.session.as_deref().or(target.as_deref()),
            )?;
            run_inbox(workspace_dir, &session_id, options.state.as_deref())
        }
        "note" => run_note(workspace_dir, target.as_deref(), options),
        "navigate" => {
            let session_id = resolve_session_id(
                workspace_dir,
                options.session.as_deref().or(target.as_deref()),
            )?;
            run_navigate(workspace_dir, &session_id, options)
        }
        "claim" => run_claim(workspace_dir, target.as_deref(), options),
        "release" => run_owned_mutation(workspace_dir, "release", target, options),
        "reply" => run_owned_mutation(workspace_dir, "reply", target, options),
        "resolve" => run_terminal_mutation(workspace_dir, "resolve", target, options),
        "abandon" => run_terminal_mutation(workspace_dir, "abandon", target, options),
        other => Err(ReviewCommandError::InvalidSubcommand {
            message: format!("unknown 'sd review' subcommand '{other}'."),
            hint: SUBCOMMAND_HINT,
        }),
    }
}

fn run_list(workspace_dir: &Path) -> Result<Value, ReviewCommandError> {
    let sessions = list_review_sessions(workspace_dir).map_err(session_failure)?;
    let entries = sessions
        .iter()
        .map(session_entry)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::Array(entries))
}

fn run_show(
    workspace_dir: &Path,
    session_id: &str,
    file_filter: Option<&str>,
    patch: bool,
) -> Result<Value, ReviewCommandError> {
    let session = require_session(workspace_dir, session_id)?;
    let structure =
        read_review_session_structure(workspace_dir, session_id).map_err(session_failure)?;
    let files = structure
        .as_ref()
        .map(|structure| {
            crate::review_sessions::filter_review_structure_files(structure, file_filter)
                .into_iter()
                .map(|file| {
                    serde_json::to_value(file).map_err(|error| {
                        ReviewCommandError::Failed(format!(
                            "could not render review structure: {error}"
                        ))
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?
        .unwrap_or_default();
    let structure_value = structure.as_ref().map(|structure| {
        json!({
            "schemaVersion": structure.schema_version,
            "generatedAt": structure.generated_at,
            "fileCount": structure.files.len(),
            "files": files,
        })
    });
    let mut result = Map::new();
    result.insert("sessionId".to_owned(), Value::String(session.session_id));
    result.insert(
        "surface".to_owned(),
        serde_json::to_value(session.manifest.surface).map_err(|error| {
            ReviewCommandError::Failed(format!("could not render review surface: {error}"))
        })?,
    );
    result.insert(
        "status".to_owned(),
        serde_json::to_value(session.manifest.status).map_err(|error| {
            ReviewCommandError::Failed(format!("could not render review status: {error}"))
        })?,
    );
    result.insert("alive".to_owned(), Value::Bool(session.alive));
    result.insert(
        "openTaskCount".to_owned(),
        Value::from(session.manifest.open_task_count),
    );
    result.insert("rev".to_owned(), Value::from(session.manifest.rev));
    result.insert(
        "createdAt".to_owned(),
        Value::String(session.manifest.created_at),
    );
    result.insert(
        "updatedAt".to_owned(),
        Value::String(session.manifest.updated_at),
    );
    result.insert(
        "runtime".to_owned(),
        session
            .runtime
            .as_ref()
            .map(runtime_value)
            .unwrap_or(Value::Null),
    );
    result.insert(
        "structure".to_owned(),
        structure_value.unwrap_or(Value::Null),
    );
    if patch {
        result.insert(
            "patch".to_owned(),
            json!({
                "included": false,
                "reason": "patch projection not available yet",
            }),
        );
    }
    Ok(Value::Object(result))
}

fn run_inbox(
    workspace_dir: &Path,
    session_id: &str,
    state_filter: Option<&str>,
) -> Result<Value, ReviewCommandError> {
    let session = require_session(workspace_dir, session_id)?;
    let tasks = list_review_tasks(ListReviewTasksInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.to_owned(),
        state: parse_state_filter(state_filter)?,
    })
    .map_err(thread_error)?;
    let tasks = tasks
        .iter()
        .map(task_value)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "sessionId": session.session_id,
        "rev": session.manifest.rev,
        "openTaskCount": session.manifest.open_task_count,
        "tasks": tasks,
    }))
}

fn native_control_request(
    session: &ReviewSessionSnapshot,
    path: &str,
    payload: Option<&Value>,
) -> Result<Value, ReviewCommandError> {
    let runtime = session
        .runtime
        .as_ref()
        .filter(|runtime| {
            session.alive && runtime.kind == crate::review_sessions::ReviewRuntimeKind::NativeViewer
        })
        .ok_or_else(|| {
            ReviewCommandError::Failed("native review control is not live".to_owned())
        })?;
    let url = runtime.url.as_deref().ok_or_else(|| {
        ReviewCommandError::Failed("native review control is not ready".to_owned())
    })?;
    crate::review_native_control::request(url, path, payload).map_err(ReviewCommandError::Failed)
}

fn run_note(
    workspace_dir: &Path,
    target: Option<&str>,
    options: ReviewOptions,
) -> Result<Value, ReviewCommandError> {
    let body = required_message(
        options.message.as_deref(),
        "review note requires -m <text>.",
    )?;
    let (session_id, thread_id) =
        resolve_note_target(workspace_dir, options.session.as_deref(), target)?;
    let session = require_session(workspace_dir, &session_id)?;
    if options.generation.is_some()
        || options.source_id.is_some()
        || options
            .hunk
            .as_deref()
            .is_some_and(|hunk| hunk.starts_with("sdh1:"))
    {
        let line = options
            .line
            .as_deref()
            .map(str::parse::<u64>)
            .transpose()
            .map_err(|error| ReviewCommandError::Invalid(error.to_string()))?;
        return native_control_request(
            &session,
            "/note",
            Some(&json!({
                "file": options.file, "sourceId": options.source_id,
                "generation": options.generation, "hunkId": options.hunk, "line": line,
                "body": body, "thread": thread_id, "actor": options.actor,
            })),
        );
    }
    let anchor = anchor_value(
        options.file.as_deref(),
        options.line.as_deref(),
        options.hunk.as_deref(),
    )?;
    let task = post_review_task(PostReviewTaskInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.clone(),
        body,
        task_id: thread_id,
        actor: options.actor,
        anchor,
        now: None,
    })
    .map_err(thread_error)?;
    mutation_value(workspace_dir, &session_id, "note", task)
}

fn run_claim(
    workspace_dir: &Path,
    target: Option<&str>,
    options: ReviewOptions,
) -> Result<Value, ReviewCommandError> {
    let session_id = resolve_session_id(workspace_dir, options.session.as_deref())?;
    require_session(workspace_dir, &session_id)?;
    let task = claim_review_task(ClaimReviewTaskInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.clone(),
        task_id: target.map(str::to_owned),
        actor: options.actor,
        if_match_rev: parse_if_match(options.if_match.as_deref())?,
        now: None,
    })
    .map_err(thread_error)?;
    mutation_value(workspace_dir, &session_id, "claim", task)
}

fn run_owned_mutation(
    workspace_dir: &Path,
    operation: &str,
    target: Option<String>,
    options: ReviewOptions,
) -> Result<Value, ReviewCommandError> {
    let task_id = required_target(target.as_deref(), operation)?;
    let message = if operation == "release" {
        Some(required_message(
            options.message.as_deref(),
            "review task release requires -m <reason>",
        )?)
    } else {
        Some(required_message(
            options.message.as_deref(),
            "review task reply requires -m <text>",
        )?)
    };
    let session_id = resolve_session_id(workspace_dir, options.session.as_deref())?;
    require_session(workspace_dir, &session_id)?;
    let task_input = TaskMutationInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.clone(),
        task_id,
        actor: options.actor,
        message: message.clone(),
        reason: message,
        if_match_rev: parse_if_match(options.if_match.as_deref())?,
        now: None,
    };
    let task = if operation == "release" {
        release_review_task(task_input)
    } else {
        reply_review_task(task_input)
    }
    .map_err(thread_error)?;
    mutation_value(workspace_dir, &session_id, operation, task)
}

fn run_terminal_mutation(
    workspace_dir: &Path,
    operation: &str,
    target: Option<String>,
    options: ReviewOptions,
) -> Result<Value, ReviewCommandError> {
    let task_id = required_target(target.as_deref(), operation)?;
    let session_id = resolve_session_id(workspace_dir, options.session.as_deref())?;
    require_session(workspace_dir, &session_id)?;
    let task_input = TaskMutationInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.clone(),
        task_id,
        actor: options.actor,
        message: options.message,
        reason: None,
        if_match_rev: parse_if_match(options.if_match.as_deref())?,
        now: None,
    };
    let task = if operation == "resolve" {
        resolve_review_task(task_input)
    } else {
        abandon_review_task(task_input)
    }
    .map_err(thread_error)?;
    mutation_value(workspace_dir, &session_id, operation, task)
}

fn mutation_value(
    workspace_dir: &Path,
    session_id: &str,
    operation: &str,
    task: ReviewTask,
) -> Result<Value, ReviewCommandError> {
    let session = require_session(workspace_dir, session_id)?;
    Ok(json!({
        "op": operation,
        "sessionId": session_id,
        "rev": session.manifest.rev,
        "openTaskCount": session.manifest.open_task_count,
        "task": task_value(&task)?,
    }))
}

fn run_navigate(
    workspace_dir: &Path,
    session_id: &str,
    options: ReviewOptions,
) -> Result<Value, ReviewCommandError> {
    let _writer =
        acquire_review_writer_guard(workspace_dir, session_id).map_err(session_failure)?;
    let session = require_session(workspace_dir, session_id)?;
    let file = options
        .file
        .as_deref()
        .map(str::trim)
        .filter(|file| !file.is_empty())
        .ok_or_else(|| {
            ReviewCommandError::Invalid("review navigate requires -f <file>.".to_owned())
        })?;
    let target_value = anchor_value(Some(file), options.line.as_deref(), options.hunk.as_deref())?
        .ok_or_else(|| {
            ReviewCommandError::Invalid("review navigate requires -f <file>.".to_owned())
        })?;
    let target: ReviewNavigationTarget = serde_json::from_value(target_value).map_err(|error| {
        ReviewCommandError::Failed(format!("could not parse review navigation target: {error}"))
    })?;
    if options.generation.is_some()
        || options.source_id.is_some()
        || options
            .hunk
            .as_deref()
            .is_some_and(|hunk| hunk.starts_with("sdh1:"))
    {
        let command_id = format!("nav-{}", Uuid::new_v4().simple());
        drop(_writer);
        return native_control_request(
            &session,
            "/navigate",
            Some(&json!({
                "file": file, "sourceId": options.source_id, "generation": options.generation,
                "hunkId": options.hunk, "line": target.line,
                "commandId": command_id, "actor": options.actor,
            })),
        );
    }
    let runtime = session.runtime.as_ref();
    let capability = runtime.is_some_and(|runtime| {
        runtime
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.iter().any(|value| value == "navigate"))
    });
    let target_file = target.file.as_str();
    if !session.alive || runtime.is_none() {
        return Ok(navigate_value(
            "unavailable",
            capability,
            &session,
            None,
            &target,
            "review session is not live",
            false,
        ));
    }
    if !capability {
        return Ok(navigate_value(
            "unavailable",
            false,
            &session,
            None,
            &target,
            "live surface does not advertise navigate",
            false,
        ));
    }
    let structure =
        read_review_session_structure(workspace_dir, session_id).map_err(session_failure)?;
    let ownership = classify_native_ownership(
        session.runtime.as_ref().map(|runtime| &runtime.kind),
        structure.as_ref(),
    );
    let mut origin = None;
    match ownership {
        NativeOwnership::Invalid(reason) => {
            return Err(ReviewCommandError::Failed(reason));
        }
        NativeOwnership::Complete => {
            let Some(structure) = structure.as_ref() else {
                return Err(ReviewCommandError::Failed(
                    "soda: native vdiff ownership is not ready.".to_owned(),
                ));
            };
            let entry = structure
                .files
                .iter()
                .find(|entry| entry.path == target_file)
                .ok_or_else(|| {
                    ReviewCommandError::Failed(format!(
                        "soda: native vdiff has no open file '{target_file}'."
                    ))
                })?;
            origin = Some(json!({
                "fileIdentity": {
                    "path": entry.path,
                    "cl": entry.cl,
                },
                "sourceIdentity": structure.source_identity.clone(),
                "bindingRevision": structure.binding_revision,
                "inventoryRevision": structure.inventory_revision,
            }));
        }
        NativeOwnership::Absent => {
            if let Some(structure) = structure.as_ref() {
                if !structure.files.is_empty() {
                    let entry = structure
                        .files
                        .iter()
                        .find(|entry| entry.path == target_file)
                        .ok_or_else(|| {
                            ReviewCommandError::Invalid(format!(
                                "file not in review structure: {target_file}"
                            ))
                        })?;
                    let mut origin_value = json!({
                        "fileIdentity": {
                            "path": entry.path,
                            "cl": entry.cl,
                        },
                        "sourceIdentity": structure
                            .source_identity
                            .clone()
                            .unwrap_or_else(|| json!({ "kind": "workingSet" })),
                    });
                    if let Some(binding_revision) = structure.binding_revision {
                        origin_value["bindingRevision"] = json!(binding_revision);
                    }
                    if let Some(inventory_revision) = structure.inventory_revision {
                        origin_value["inventoryRevision"] = json!(inventory_revision);
                    }
                    origin = Some(origin_value);
                }
            }
        }
    }

    let now = current_timestamp().map_err(session_failure)?;
    let command_id = format!("nav-{}", Uuid::new_v4().simple());
    let actor = options.actor.unwrap_or_else(|| "agent".to_owned());
    let command_path = session.dir.join("runtime").join("command.json");
    let mut command = json!({
        "schemaVersion": 1,
        "type": "navigate",
        "id": command_id,
        "ts": now,
        "status": "pending",
        "target": target,
        "actor": actor,
    });
    if let Some(origin) = origin {
        command["origin"] = origin;
    }
    write_navigation_command(&command_path, &command)?;
    append_navigation_event(
        &session.dir,
        &json!({
            "schemaVersion": 1,
            "type": "nav.requested",
            "ts": command["ts"],
            "commandId": command["id"],
            "target": command["target"],
            "actor": command["actor"],
        }),
    )?;
    drop(_writer);
    let notified_worker = runtime
        .and_then(|runtime| runtime.url.as_deref())
        .is_some_and(|url| notify_navigation_worker(url, &command));
    let accepted_writer =
        acquire_review_writer_guard(workspace_dir, session_id).map_err(session_failure)?;
    let mut accepted = match fs::read_to_string(&command_path) {
        Ok(contents) => serde_json::from_str::<Value>(&contents).map_err(|source| {
            ReviewCommandError::Failed(format!(
                "could not parse navigation command {}: {source}",
                command_path.display()
            ))
        })?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Value::Null,
        Err(source) => {
            return Err(ReviewCommandError::Failed(format!(
                "could not reread navigation command {}: {source}",
                command_path.display()
            )))
        }
    };
    let can_accept = accepted.get("id").and_then(Value::as_str) == Some(command_id.as_str())
        && !matches!(
            accepted.get("status").and_then(Value::as_str),
            Some("applied") | Some("failed")
        );
    if can_accept {
        accepted["status"] = Value::String("accepted".to_owned());
        write_navigation_command(&command_path, &accepted)?;
    }
    drop(accepted_writer);
    let accepted_target = if accepted.get("id").and_then(Value::as_str) == Some(command_id.as_str())
    {
        accepted
            .get("target")
            .cloned()
            .unwrap_or_else(|| command["target"].clone())
    } else {
        command["target"].clone()
    };
    let accepted_target: ReviewNavigationTarget =
        serde_json::from_value(accepted_target).map_err(|error| {
            ReviewCommandError::Failed(format!(
                "could not parse accepted review navigation target: {error}"
            ))
        })?;
    Ok(navigate_value(
        "accepted",
        true,
        &session,
        Some(command_id),
        &accepted_target,
        "",
        notified_worker,
    ))
}

fn navigate_value(
    status: &str,
    capability: bool,
    session: &ReviewSessionSnapshot,
    command_id: Option<String>,
    target: &ReviewNavigationTarget,
    reason: &str,
    notified_worker: bool,
) -> Value {
    json!({
        "op": "navigate",
        "status": status,
        "capability": capability,
        "sessionId": session.session_id,
        "alive": session.alive,
        "commandId": command_id,
        "target": target,
        "reason": if reason.is_empty() { Value::Null } else { Value::String(reason.to_owned()) },
        "notifiedWorker": notified_worker,
        "rev": session.manifest.rev,
    })
}

fn write_navigation_command(path: &Path, command: &Value) -> Result<(), ReviewCommandError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            ReviewCommandError::Failed(format!(
                "could not create review navigation directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    crate::sidecar::write_json_atomic(path, command).map_err(|error| {
        ReviewCommandError::Failed(format!(
            "could not write review navigation command {}: {error}",
            path.display()
        ))
    })
}

fn append_navigation_event(session_dir: &Path, event: &Value) -> Result<(), ReviewCommandError> {
    let path = session_dir.join("journal.ndjson");
    let mut bytes = serde_json::to_vec(event).map_err(|error| {
        ReviewCommandError::Failed(format!("could not encode navigation event: {error}"))
    })?;
    bytes.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| {
            ReviewCommandError::Failed(format!(
                "could not open review journal {}: {error}",
                path.display()
            ))
        })?;
    file.write_all(&bytes).map_err(|error| {
        ReviewCommandError::Failed(format!(
            "could not append review navigation event {}: {error}",
            path.display()
        ))
    })
}

struct WorkerEndpoint {
    authority: String,
    socket_address: String,
    target: String,
}

impl WorkerEndpoint {
    fn parse(url: &str) -> Option<Self> {
        let remainder = url.strip_prefix("http://")?;
        let authority_end = remainder
            .char_indices()
            .find_map(|(index, character)| (character == '/' || character == '?').then_some(index))
            .unwrap_or(remainder.len());
        let authority = &remainder[..authority_end];
        if authority.is_empty() {
            return None;
        }
        let suffix = &remainder[authority_end..];
        let query = suffix
            .split_once('?')
            .map(|(_, query)| query)
            .unwrap_or_default();
        let target = if query.is_empty() {
            "/navigate".to_owned()
        } else {
            format!("/navigate?{query}")
        };
        let (socket_host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let close = rest.find(']')?;
            let host = &rest[..close];
            let port = rest[close + 1..]
                .strip_prefix(':')
                .map(str::parse::<u16>)
                .transpose()
                .ok()?
                .unwrap_or(80);
            (format!("[{host}]"), port)
        } else {
            let (host, port) = authority
                .rsplit_once(':')
                .map(|(host, port)| (host, port.parse::<u16>()))
                .map(|(host, port)| (host, port.ok()))
                .unwrap_or((authority, Some(80)));
            (host.to_owned(), port?)
        };
        Some(Self {
            authority: authority.to_owned(),
            socket_address: format!("{socket_host}:{port}"),
            target,
        })
    }
}

fn notify_navigation_worker(url: &str, command: &Value) -> bool {
    let result = (|| -> io::Result<bool> {
        let endpoint = WorkerEndpoint::parse(url).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "invalid review worker URL")
        })?;
        let body = serde_json::to_vec(command)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let deadline = Instant::now() + REVIEW_NAVIGATION_TIMEOUT;
        let address = endpoint
            .socket_address
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "worker address unavailable",
                )
            })?;
        let mut stream = TcpStream::connect_timeout(&address, remaining_timeout(deadline)?)?;
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            endpoint.target,
            endpoint.authority,
            body.len()
        );
        stream.set_write_timeout(Some(remaining_timeout(deadline)?))?;
        stream.write_all(request.as_bytes())?;
        stream.write_all(&body)?;

        let mut status_line = Vec::new();
        loop {
            stream.set_read_timeout(Some(remaining_timeout(deadline)?))?;
            let mut byte = [0_u8; 1];
            let read = stream.read(&mut byte)?;
            if read == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "worker closed the response before its status line",
                ));
            }
            status_line.push(byte[0]);
            if status_line.ends_with(b"\r\n") {
                break;
            }
        }
        let status_line = std::str::from_utf8(&status_line)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid worker response"))?;
        Ok((200..300).contains(&status))
    })();
    result.unwrap_or(false)
}

fn remaining_timeout(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "review worker notification timed out",
            )
        })
}

fn resolve_note_target(
    workspace_dir: &Path,
    explicit_session: Option<&str>,
    target: Option<&str>,
) -> Result<(String, Option<String>), ReviewCommandError> {
    if let Some(session_id) = explicit_session
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Ok((session_id.to_owned(), target.map(str::to_owned)));
    }
    if let Some(token) = target.map(str::trim).filter(|value| !value.is_empty()) {
        if read_review_session(workspace_dir, token)
            .map_err(session_failure)?
            .is_some()
        {
            return Ok((token.to_owned(), None));
        }
        return Ok((
            resolve_session_id(workspace_dir, None)?,
            Some(token.to_owned()),
        ));
    }
    Ok((resolve_session_id(workspace_dir, None)?, None))
}

fn resolve_session_id(
    workspace_dir: &Path,
    explicit: Option<&str>,
) -> Result<String, ReviewCommandError> {
    if let Some(session_id) = explicit.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(session_id.to_owned());
    }
    let sessions = list_review_sessions(workspace_dir).map_err(session_failure)?;
    let running = sessions
        .iter()
        .filter(|session| session.manifest.status == ReviewSessionStatus::Running && session.alive)
        .collect::<Vec<_>>();
    if running.len() == 1 {
        return Ok(running[0].session_id.clone());
    }
    if sessions.len() == 1 {
        return Ok(sessions[0].session_id.clone());
    }
    if sessions.is_empty() {
        return Err(ReviewCommandError::Invalid(
            "no review session found.".to_owned(),
        ));
    }
    Err(ReviewCommandError::Invalid(format!(
        "multiple review sessions exist; pass a session id. Candidates: {}.",
        sessions
            .iter()
            .map(|session| session.session_id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

fn require_session(
    workspace_dir: &Path,
    session_id: &str,
) -> Result<ReviewSessionSnapshot, ReviewCommandError> {
    match read_review_session(workspace_dir, session_id).map_err(session_failure)? {
        Some(session) => Ok(session),
        None => Err(ReviewCommandError::Invalid(format!(
            "review session not found: {session_id}"
        ))),
    }
}

fn session_entry(session: &ReviewSessionSnapshot) -> Result<Value, ReviewCommandError> {
    Ok(json!({
        "sessionId": session.session_id,
        "surface": serde_json::to_value(&session.manifest.surface).expect("review surface serializes"),
        "status": serde_json::to_value(&session.manifest.status).expect("review status serializes"),
        "alive": session.alive,
        "openTaskCount": session.manifest.open_task_count,
        "rev": session.manifest.rev,
        "updatedAt": session.manifest.updated_at,
        "runtimeKind": session.runtime.as_ref().map(|runtime| serde_json::to_value(&runtime.kind).expect("runtime kind serializes")).unwrap_or(Value::Null),
        "pid": session.runtime.as_ref().map(|runtime| Value::from(runtime.pid)).unwrap_or(Value::Null),
        "url": session.runtime.as_ref().and_then(|runtime| runtime.url.clone()).map(Value::String).unwrap_or(Value::Null),
    }))
}

fn runtime_value(runtime: &crate::review_sessions::ReviewSessionRuntime) -> Value {
    json!({
        "kind": serde_json::to_value(&runtime.kind).expect("runtime kind serializes"),
        "pid": runtime.pid,
        "url": runtime.url,
        "heartbeatAt": runtime.heartbeat_at,
    })
}

fn task_value(task: &ReviewTask) -> Result<Value, ReviewCommandError> {
    Ok(json!({
        "taskId": task.task_id,
        "threadId": task.thread_id,
        "status": serde_json::to_value(task.status).expect("task status serializes"),
        "state": serde_json::to_value(task.state).expect("task state serializes"),
        "queue": serde_json::to_value(task.queue).expect("task queue serializes"),
        "needsAgent": task.needs_agent,
        "messages": task.messages,
        "body": task.body,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
        "anchor": task.anchor.clone().unwrap_or(Value::Null),
        "actor": task.actor.clone().map(Value::String).unwrap_or(Value::Null),
        "claimedBy": task.claimed_by.clone().map(Value::String).unwrap_or(Value::Null),
        "claimedAt": task.claimed_at.clone().map(Value::String).unwrap_or(Value::Null),
        "lastMessage": task.last_message.clone().map(Value::String).unwrap_or(Value::Null),
        "lastRole": task.last_role.map(|role| serde_json::to_value(role).expect("message role serializes")).unwrap_or(Value::Null),
        "lastReason": task.last_reason.clone().map(Value::String).unwrap_or(Value::Null),
    }))
}

fn required_message(value: Option<&str>, message: &str) -> Result<String, ReviewCommandError> {
    let value = value.map(str::trim).filter(|value| !value.is_empty());
    value
        .map(str::to_owned)
        .ok_or_else(|| ReviewCommandError::Invalid(message.to_owned()))
}

fn required_target(target: Option<&str>, operation: &str) -> Result<String, ReviewCommandError> {
    target
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            ReviewCommandError::Invalid(format!("'sd review {operation}' requires a thread id."))
        })
}

fn parse_if_match(value: Option<&str>) -> Result<Option<u64>, ReviewCommandError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    value
        .parse::<u64>()
        .map(Some)
        .map_err(|_| ReviewCommandError::Invalid(format!("invalid -r rev '{value}'.")))
}

fn parse_state_filter(
    value: Option<&str>,
) -> Result<Option<Vec<ReviewTaskState>>, ReviewCommandError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    let mut states = Vec::new();
    for part in value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        let state = match part.to_ascii_lowercase().as_str() {
            "active" => ReviewTaskState::Active,
            "resolved" => ReviewTaskState::Resolved,
            "abandoned" => ReviewTaskState::Abandoned,
            "waiting" => ReviewTaskState::Waiting,
            "claimed" => ReviewTaskState::Claimed,
            "idle" => ReviewTaskState::Idle,
            "replied" => ReviewTaskState::Replied,
            _ => {
                return Err(ReviewCommandError::Invalid(format!(
                    "invalid inbox state '{part}'."
                )))
            }
        };
        states.push(state);
    }
    Ok((!states.is_empty()).then_some(states))
}

fn anchor_value(
    file: Option<&str>,
    line: Option<&str>,
    hunk: Option<&str>,
) -> Result<Option<Value>, ReviewCommandError> {
    let line = line
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            value.parse::<u64>().map_err(|_| {
                ReviewCommandError::Invalid(
                    "review note line must be a positive integer".to_owned(),
                )
            })
        })
        .transpose()?;
    let file = file.map(str::trim).filter(|value| !value.is_empty());
    let hunk = hunk.map(str::trim).filter(|value| !value.is_empty());
    let mut object = Map::new();
    if let Some(file) = file {
        object.insert("file".to_owned(), Value::String(file.to_owned()));
    }
    if let Some(line) = line {
        object.insert("line".to_owned(), Value::from(line));
    }
    if let Some(hunk) = hunk {
        object.insert("hunkId".to_owned(), Value::String(hunk.to_owned()));
    }
    if object.is_empty() {
        return Ok(None);
    }
    let anchor = normalize_review_task_anchor(Some(Value::Object(object))).map_err(thread_error)?;
    Ok(anchor)
}

fn session_failure(error: ReviewSessionError) -> ReviewCommandError {
    ReviewCommandError::Failed(error.to_string())
}

fn thread_error(error: ReviewThreadError) -> ReviewCommandError {
    match error {
        ReviewThreadError::InvalidInput(_)
        | ReviewThreadError::Conflict
        | ReviewThreadError::NotFound
        | ReviewThreadError::State => ReviewCommandError::Invalid(error.to_string()),
        ReviewThreadError::Session(error) => session_failure(error),
        ReviewThreadError::Projection(error) => ReviewCommandError::Failed(error.to_string()),
        ReviewThreadError::Json { source, .. } => ReviewCommandError::Failed(source.to_string()),
        ReviewThreadError::Io { source, .. } => ReviewCommandError::Failed(source.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_sessions::{
        create_review_session, update_review_session_runtime, write_review_session_structure,
        CreateReviewSessionInput, ReviewRuntimeKind, ReviewSessionRuntimeInput,
        ReviewSessionStructure, ReviewSessionSurface, ReviewStructureFile,
    };
    use crate::workspace_paths::WorkspacePaths;
    use git2::Repository;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;
    use tiny_http::{Response, Server};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn require<T, E: std::fmt::Debug>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error:?}"),
        }
    }

    fn require_some<T>(option: Option<T>, context: &str) -> T {
        match option {
            Some(value) => value,
            None => panic!("{context}: value was missing"),
        }
    }

    fn require_err<T, E: std::fmt::Debug>(result: Result<T, E>, context: &str) -> E {
        match result {
            Ok(_) => panic!("{context}: operation unexpectedly succeeded"),
            Err(error) => error,
        }
    }

    struct Fixture {
        root: PathBuf,
        workspace: PathBuf,
    }

    impl Fixture {
        fn new(initialize: bool) -> Self {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("soda-review-command-{id}"));
            if root.exists() {
                require(fs::remove_dir_all(&root), "clean fixture root");
            }
            require(fs::create_dir_all(&root), "fixture root");
            require(Repository::init(&root), "fixture repository");
            let workspace = WorkspacePaths::from_repo_root(&root).root().to_path_buf();
            if initialize {
                require(
                    crate::workspace_init::ensure_repo_identity(&root),
                    "repository identity",
                );
                require(
                    crate::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z"),
                    "initialize workspace",
                );
            }
            require(
                create_review_session(CreateReviewSessionInput {
                    workspace_dir: workspace.clone(),
                    repo_root: root.clone(),
                    session_id: "session-a".to_owned(),
                    surface: ReviewSessionSurface::Vdiff,
                    cwd: root.clone(),
                    open_task_count: 0,
                    title: None,
                    now: Some("2026-01-01T00:00:00.000Z".to_owned()),
                }),
                "fixture session",
            );
            require(
                update_review_session_runtime(
                    crate::review_sessions::UpdateReviewSessionRuntimeInput {
                        workspace_dir: workspace.clone(),
                        session_id: "session-a".to_owned(),
                        runtime: ReviewSessionRuntimeInput {
                            kind: ReviewRuntimeKind::VdiffWorker,
                            pid: std::process::id(),
                            started_at: "2026-01-01T00:00:00.000Z".to_owned(),
                            heartbeat_at: "2026-01-01T00:00:00.000Z".to_owned(),
                            url: None,
                            capabilities: vec!["navigate".to_owned()],
                        },
                        now: Some("2026-01-01T00:00:01.000Z".to_owned()),
                    },
                ),
                "fixture runtime",
            );
            require(
                write_review_session_structure(
                    &workspace,
                    "session-a",
                    &ReviewSessionStructure {
                        schema_version: 1,
                        session_id: "session-a".to_owned(),
                        generated_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        files: vec![ReviewStructureFile {
                            id: "default\nsrc/lib.rs".to_owned(),
                            path: "src/lib.rs".to_owned(),
                            cl: "default".to_owned(),
                            action: "edit".to_owned(),
                            additions: Some(1.0),
                            deletions: Some(0.0),
                        }],
                        source_identity: None,
                        binding_revision: None,
                        inventory_revision: None,
                    },
                ),
                "fixture structure",
            );
            Self { root, workspace }
        }

        fn run(&self, args: &[&str]) -> Result<Value, ReviewCommandError> {
            let args = args
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>();
            run(&args, &self.root)
        }
    }

    #[test]
    fn review_command_covers_all_verbs_and_persists_results() {
        let fixture = Fixture::new(false);
        assert!(require(fixture.run(&["list"]), "list").is_array());
        assert!(require(fixture.run(&["show", "session-a"]), "show").is_object());
        assert!(require(fixture.run(&["inbox", "session-a"]), "inbox").is_object());
        let note = require(
            fixture.run(&[
                "note",
                "session-a",
                "-m",
                "tighten guard",
                "-f",
                "src/lib.rs",
                "-l",
                "2",
            ]),
            "note",
        );
        let task_id = require_some(note["task"]["taskId"].as_str(), "task id").to_owned();
        assert_eq!(note["op"], "note");
        require(
            fixture.run(&["claim", &task_id, "-s", "session-a"]),
            "claim",
        );
        require(
            fixture.run(&["reply", &task_id, "-s", "session-a", "-m", "fixed"]),
            "reply",
        );
        require(
            fixture.run(&[
                "release",
                &task_id,
                "-s",
                "session-a",
                "-m",
                "needs another pass",
            ]),
            "release",
        );
        require(
            fixture.run(&["note", &task_id, "-s", "session-a", "-m", "please recheck"]),
            "append",
        );
        require(
            fixture.run(&["claim", &task_id, "-s", "session-a"]),
            "claim again",
        );
        require(
            fixture.run(&["resolve", &task_id, "-s", "session-a"]),
            "resolve",
        );
        require(
            fixture.run(&[
                "note",
                &task_id,
                "-s",
                "session-a",
                "-m",
                "reopen for scope",
            ]),
            "reopen",
        );
        require(
            fixture.run(&["claim", &task_id, "-s", "session-a"]),
            "claim third",
        );
        require(
            fixture.run(&["abandon", &task_id, "-s", "session-a", "-m", "out of scope"]),
            "abandon",
        );
        let navigate = require(
            fixture.run(&["navigate", "session-a", "-f", "src/lib.rs", "-l", "2"]),
            "navigate",
        );
        assert_eq!(navigate["status"], "accepted");
        let command: Value = require(
            serde_json::from_str(&require(
                fs::read_to_string(
                    fixture
                        .workspace
                        .join("review/sessions/session-a/runtime/command.json"),
                ),
                "command file",
            )),
            "command JSON",
        );
        assert_eq!(command["status"], "accepted");
    }

    #[test]
    fn review_rejects_uninitialized_workspace_before_journal_capture() {
        let fixture = Fixture::new(false);
        let output = crate::render_at(&fixture.root, ["review", "list"]);
        assert_eq!(output.exit_code, crate::COMMAND_ERROR_EXIT_CODE);
        let envelope: Value = require(serde_json::from_str(&output.stdout), "error envelope");
        assert_eq!(
            envelope["error"],
            format!("soda: {} - not a soda workspace.", fixture.root.display())
        );
        assert_eq!(
            envelope["hint"],
            "Run sd init to initialize soda in this repository."
        );
    }

    #[test]
    fn initialized_review_command_captures_runtime_journal() {
        let fixture = Fixture::new(true);
        let output = crate::render_at(&fixture.root, ["review", "list"]);
        assert_eq!(output.exit_code, crate::SUCCESS_EXIT_CODE);
        let records = crate::journal::read_records(
            WorkspacePaths::from_repo_root(&fixture.root).journal_dir(),
            isize::MAX,
        )
        .records;
        assert!(records.iter().any(|record| matches!(
            record,
            crate::journal::JournalRecord::Begin { command, .. } if command == "review"
        )));
        assert!(records
            .iter()
            .any(|record| matches!(record, crate::journal::JournalRecord::End { .. })));
    }

    #[test]
    fn navigate_notifies_worker_with_pending_command_and_preserves_token() {
        let fixture = Fixture::new(false);
        let server = require(Server::http("127.0.0.1:0"), "navigation test server");
        let address = server.server_addr().to_string();
        let (sender, receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut request = require(server.recv(), "navigation request");
            let method = request.method().as_str().to_owned();
            let path = request.url().to_owned();
            let mut body = String::new();
            require(
                request.as_reader().read_to_string(&mut body),
                "navigation request body",
            );
            require(
                sender.send((method, path, body)),
                "capture navigation request",
            );
            require(request.respond(Response::empty(204)), "navigation response");
        });
        require(
            update_review_session_runtime(
                crate::review_sessions::UpdateReviewSessionRuntimeInput {
                    workspace_dir: fixture.workspace.clone(),
                    session_id: "session-a".to_owned(),
                    runtime: ReviewSessionRuntimeInput {
                        kind: ReviewRuntimeKind::VdiffWorker,
                        pid: std::process::id(),
                        started_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        heartbeat_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        url: Some(format!("http://{address}/?token=worker-token")),
                        capabilities: vec!["navigate".to_owned()],
                    },
                    now: Some("2026-01-01T00:00:02.000Z".to_owned()),
                },
            ),
            "worker runtime",
        );

        let result = require(
            fixture.run(&["navigate", "session-a", "-f", "src/lib.rs", "-l", "2"]),
            "navigate",
        );
        assert_eq!(result["status"], "accepted");
        assert_eq!(result["notifiedWorker"], true);
        let (method, path, body) = require(
            receiver.recv_timeout(Duration::from_secs(2)),
            "captured navigation request",
        );
        require(worker.join(), "navigation worker");
        assert_eq!(method, "POST");
        assert_eq!(path, "/navigate?token=worker-token");
        let pending: Value = require(serde_json::from_str(&body), "pending command");
        assert_eq!(pending["status"], "pending");
        assert_eq!(pending["type"], "navigate");
        assert_eq!(pending["target"]["file"], "src/lib.rs");
        assert_eq!(pending["target"]["line"], 2);
        let persisted: Value = require(
            serde_json::from_str(&require(
                fs::read_to_string(
                    fixture
                        .workspace
                        .join("review/sessions/session-a/runtime/command.json"),
                ),
                "accepted command",
            )),
            "accepted command JSON",
        );
        assert_eq!(persisted["status"], "accepted");
        assert_eq!(persisted["id"], pending["id"]);
    }

    #[test]
    fn navigate_does_not_report_a_truncated_worker_status_line_as_notified() {
        let fixture = Fixture::new(false);
        let listener = require(TcpListener::bind("127.0.0.1:0"), "navigation test listener");
        let address = require(listener.local_addr(), "navigation worker address");
        let worker = thread::spawn(move || {
            let (mut stream, _) = require(listener.accept(), "navigation request");
            let mut request = [0_u8; 1024];
            let bytes_read = require(stream.read(&mut request), "navigation request bytes");
            assert!(bytes_read > 0, "navigation request must not be empty");
            let mut response = b"HTTP/1.1 204 ".to_vec();
            response.extend(vec![b'X'; 200]);
            require(stream.write_all(&response), "truncated status line");
        });
        require(
            update_review_session_runtime(
                crate::review_sessions::UpdateReviewSessionRuntimeInput {
                    workspace_dir: fixture.workspace.clone(),
                    session_id: "session-a".to_owned(),
                    runtime: ReviewSessionRuntimeInput {
                        kind: ReviewRuntimeKind::VdiffWorker,
                        pid: std::process::id(),
                        started_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        heartbeat_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        url: Some(format!("http://{address}/?token=worker-token")),
                        capabilities: vec!["navigate".to_owned()],
                    },
                    now: Some("2026-01-01T00:00:02.000Z".to_owned()),
                },
            ),
            "worker runtime",
        );

        let result = require(
            fixture.run(&["navigate", "session-a", "-f", "src/lib.rs", "-l", "2"]),
            "navigate",
        );
        let command: Value = require(
            serde_json::from_str(&require(
                fs::read_to_string(
                    fixture
                        .workspace
                        .join("review/sessions/session-a/runtime/command.json"),
                ),
                "accepted command",
            )),
            "accepted command JSON",
        );
        require(worker.join(), "navigation worker");

        assert_eq!(
            (
                result["status"].as_str(),
                result["notifiedWorker"].as_bool(),
                command["status"].as_str()
            ),
            (Some("accepted"), Some(false), Some("accepted"))
        );
    }

    #[test]
    fn navigate_respects_the_total_worker_notification_deadline() {
        let fixture = Fixture::new(false);
        let listener = require(TcpListener::bind("127.0.0.1:0"), "navigation test listener");
        let address = require(listener.local_addr(), "navigation worker address");
        let (cancel_sender, cancel_receiver) = mpsc::channel();
        let worker = thread::spawn(move || {
            let (mut stream, _) = require(listener.accept(), "navigation request");
            let mut request = [0_u8; 1024];
            let bytes_read = require(stream.read(&mut request), "navigation request bytes");
            assert!(bytes_read > 0, "navigation request must not be empty");
            require(stream.write_all(b"HTTP/1.1 204 "), "initial status line");
            if cancel_receiver
                .recv_timeout(Duration::from_millis(400))
                .is_ok()
            {
                return;
            }
            require(stream.write_all(b"No Content"), "status reason phrase");
            if cancel_receiver
                .recv_timeout(Duration::from_millis(400))
                .is_ok()
            {
                return;
            }
            require(stream.write_all(b"\r\n"), "status line terminator");
        });
        require(
            update_review_session_runtime(
                crate::review_sessions::UpdateReviewSessionRuntimeInput {
                    workspace_dir: fixture.workspace.clone(),
                    session_id: "session-a".to_owned(),
                    runtime: ReviewSessionRuntimeInput {
                        kind: ReviewRuntimeKind::VdiffWorker,
                        pid: std::process::id(),
                        started_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        heartbeat_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        url: Some(format!("http://{address}/?token=worker-token")),
                        capabilities: vec!["navigate".to_owned()],
                    },
                    now: Some("2026-01-01T00:00:02.000Z".to_owned()),
                },
            ),
            "worker runtime",
        );

        let result = require(
            fixture.run(&["navigate", "session-a", "-f", "src/lib.rs", "-l", "2"]),
            "navigate",
        );
        let command: Value = require(
            serde_json::from_str(&require(
                fs::read_to_string(
                    fixture
                        .workspace
                        .join("review/sessions/session-a/runtime/command.json"),
                ),
                "accepted command",
            )),
            "accepted command JSON",
        );
        require(cancel_sender.send(()), "cancel navigation worker");
        require(worker.join(), "navigation worker");

        assert_eq!(
            (
                result["status"].as_str(),
                result["notifiedWorker"].as_bool(),
                command["status"].as_str()
            ),
            (Some("accepted"), Some(false), Some("accepted"))
        );
    }

    #[test]
    fn navigate_accepts_durable_command_when_worker_notification_fails() {
        let fixture = Fixture::new(false);
        require(
            update_review_session_runtime(
                crate::review_sessions::UpdateReviewSessionRuntimeInput {
                    workspace_dir: fixture.workspace.clone(),
                    session_id: "session-a".to_owned(),
                    runtime: ReviewSessionRuntimeInput {
                        kind: ReviewRuntimeKind::VdiffWorker,
                        pid: std::process::id(),
                        started_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        heartbeat_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        url: Some("not-a-worker-url".to_owned()),
                        capabilities: vec!["navigate".to_owned()],
                    },
                    now: Some("2026-01-01T00:00:02.000Z".to_owned()),
                },
            ),
            "worker runtime",
        );

        let result = require(
            fixture.run(&["navigate", "session-a", "-f", "src/lib.rs", "-l", "2"]),
            "navigate",
        );
        assert_eq!(result["status"], "accepted");
        assert_eq!(result["notifiedWorker"], false);
        let command: Value = require(
            serde_json::from_str(&require(
                fs::read_to_string(
                    fixture
                        .workspace
                        .join("review/sessions/session-a/runtime/command.json"),
                ),
                "accepted command",
            )),
            "accepted command JSON",
        );
        assert_eq!(command["status"], "accepted");
    }

    #[test]
    fn review_command_rejects_invalid_options_and_ambiguous_selection() {
        let fixture = Fixture::new(false);
        let error = require_err(fixture.run(&["inbox", "-t", "missing"]), "state error");
        assert!(
            matches!(error, ReviewCommandError::Invalid(message) if message.contains("invalid inbox state"))
        );
        let error = require_err(fixture.run(&["reply", "thread-a"]), "missing message");
        assert!(
            matches!(error, ReviewCommandError::Invalid(message) if message.contains("requires -m"))
        );
        let error = require_err(
            fixture.run(&["navigate", "session-a", "-l", "2"]),
            "missing file",
        );
        assert!(
            matches!(error, ReviewCommandError::Invalid(message) if message.contains("requires -f"))
        );
    }
}

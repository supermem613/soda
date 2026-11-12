use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;

use serde_json::{Map, Number, Value};
use uuid::Uuid;

use crate::review_sessions::{
    acquire_review_writer_guard, current_timestamp, is_ecmascript_whitespace, number_value,
    read_review_session, ReviewSessionError, ReviewSessionSnapshot,
};

pub use super::events::{
    ReviewMessageRole, ReviewQueueState, ReviewTask, ReviewTaskAnchor, ReviewTaskError,
    ReviewTaskState, ReviewTaskStatus, ReviewThreadMessage,
};

#[derive(Debug)]
pub enum ReviewThreadError {
    InvalidInput(String),
    Conflict,
    NotFound,
    State,
    Session(ReviewSessionError),
    Projection(ReviewTaskError),
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ReviewThreadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) => formatter.write_str(message),
            Self::Conflict => formatter.write_str("review session revision conflict"),
            Self::NotFound => formatter.write_str("review task was not found"),
            Self::State => formatter.write_str("review task is in an invalid state"),
            Self::Session(source) => source.fmt(formatter),
            Self::Projection(source) => source.fmt(formatter),
            Self::Json { path, source } => {
                write!(
                    formatter,
                    "could not encode review thread data {}: {source}",
                    path.display()
                )
            }
            Self::Io {
                operation,
                path,
                source,
            } => write!(
                formatter,
                "could not {operation} {}: {source}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ReviewThreadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(source) => Some(source),
            Self::Projection(source) => Some(source),
            Self::Json { source, .. } => Some(source),
            Self::Io { source, .. } => Some(source),
            Self::InvalidInput(_) | Self::Conflict | Self::NotFound | Self::State => None,
        }
    }
}

impl From<ReviewSessionError> for ReviewThreadError {
    fn from(source: ReviewSessionError) -> Self {
        Self::Session(source)
    }
}

impl From<ReviewTaskError> for ReviewThreadError {
    fn from(source: ReviewTaskError) -> Self {
        Self::Projection(source)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PostReviewTaskInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub body: String,
    pub task_id: Option<String>,
    pub actor: Option<String>,
    pub anchor: Option<ReviewTaskAnchor>,
    pub now: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaimReviewTaskInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub task_id: Option<String>,
    pub actor: Option<String>,
    pub if_match_rev: Option<u64>,
    pub now: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TaskMutationInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub task_id: String,
    pub actor: Option<String>,
    pub message: Option<String>,
    pub reason: Option<String>,
    pub if_match_rev: Option<u64>,
    pub now: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListReviewTasksInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub state: Option<Vec<ReviewTaskState>>,
}

pub fn post_review_task(input: PostReviewTaskInput) -> Result<ReviewTask, ReviewThreadError> {
    let _writer = acquire_review_writer_guard(&input.workspace_dir, &input.session_id)?;
    let session = require_session(&input.workspace_dir, &input.session_id)?;
    let timestamp = event_timestamp(input.now)?;
    let body = trim_ecmascript(&input.body).to_owned();
    if body.is_empty() {
        return Err(ReviewThreadError::InvalidInput(
            "review task body is required".to_owned(),
        ));
    }
    let actor = actor_or_default(input.actor.as_deref(), "human");
    let task_id = match input.task_id {
        Some(task_id) => sanitize_task_id(&task_id)?,
        None => mint_task_id(&timestamp),
    };
    let tasks = project_tasks(&input.workspace_dir, &input.session_id)?;

    let event = if tasks.iter().any(|task| task.task_id == task_id) {
        let mut event = base_event("task.message", &timestamp, &task_id, session.manifest.rev);
        event.insert("role".to_owned(), Value::String("human".to_owned()));
        event.insert("actor".to_owned(), Value::String(actor));
        event.insert(
            "messageId".to_owned(),
            Value::String(mint_message_id(&timestamp, "h")),
        );
        event.insert("message".to_owned(), Value::String(body.clone()));
        event.insert("body".to_owned(), Value::String(body));
        event
    } else {
        let mut event = base_event("task.created", &timestamp, &task_id, session.manifest.rev);
        event.insert("role".to_owned(), Value::String("human".to_owned()));
        event.insert("actor".to_owned(), Value::String(actor));
        event.insert(
            "messageId".to_owned(),
            Value::String(mint_message_id(&timestamp, "h")),
        );
        event.insert("message".to_owned(), Value::String(body.clone()));
        event.insert("body".to_owned(), Value::String(body));
        if let Some(anchor) = normalize_review_task_anchor(input.anchor)? {
            event.insert("anchor".to_owned(), anchor);
        }
        event
    };

    commit_event(
        &session,
        &input.workspace_dir,
        &input.session_id,
        event,
        &timestamp,
    )?;
    projected_task(&input.workspace_dir, &input.session_id, &task_id)
}

pub fn list_review_tasks(
    input: ListReviewTasksInput,
) -> Result<Vec<ReviewTask>, ReviewThreadError> {
    require_session(&input.workspace_dir, &input.session_id)?;
    let mut tasks = project_tasks(&input.workspace_dir, &input.session_id)?;
    if let Some(allowed) = input.state {
        tasks.retain(|task| matches_state_filter(task, &allowed));
    }
    Ok(tasks)
}

pub fn claim_review_task(input: ClaimReviewTaskInput) -> Result<ReviewTask, ReviewThreadError> {
    let _writer = acquire_review_writer_guard(&input.workspace_dir, &input.session_id)?;
    let session = require_session(&input.workspace_dir, &input.session_id)?;
    assert_if_match(session.manifest.rev, input.if_match_rev)?;
    let timestamp = event_timestamp(input.now)?;
    let tasks = project_tasks(&input.workspace_dir, &input.session_id)?;
    let task_id = input.task_id.as_deref().map(sanitize_task_id).transpose()?;
    let task = match task_id.as_deref() {
        Some(task_id) => tasks.iter().find(|task| task.task_id == task_id),
        None => tasks
            .iter()
            .find(|task| task.needs_agent && task.claimed_by.is_none()),
    }
    .ok_or(ReviewThreadError::NotFound)?;

    if task.status != ReviewTaskStatus::Active || task.claimed_by.is_some() || !task.needs_agent {
        return Err(ReviewThreadError::State);
    }

    let task_id = task.task_id.clone();
    let mut event = base_event("task.claimed", &timestamp, &task_id, session.manifest.rev);
    event.insert(
        "actor".to_owned(),
        Value::String(actor_or_default(input.actor.as_deref(), "agent")),
    );
    commit_event(
        &session,
        &input.workspace_dir,
        &input.session_id,
        event,
        &timestamp,
    )?;
    projected_task(&input.workspace_dir, &input.session_id, &task_id)
}

pub fn reply_review_task(input: TaskMutationInput) -> Result<ReviewTask, ReviewThreadError> {
    mutate_owned_task(input, OwnedMutation::Reply)
}

pub fn release_review_task(input: TaskMutationInput) -> Result<ReviewTask, ReviewThreadError> {
    mutate_owned_task(input, OwnedMutation::Release)
}

pub fn resolve_review_task(input: TaskMutationInput) -> Result<ReviewTask, ReviewThreadError> {
    mutate_terminal_task(input, TerminalMutation::Resolve)
}

pub fn abandon_review_task(input: TaskMutationInput) -> Result<ReviewTask, ReviewThreadError> {
    mutate_terminal_task(input, TerminalMutation::Abandon)
}

pub fn normalize_review_task_anchor(
    anchor: Option<ReviewTaskAnchor>,
) -> Result<Option<ReviewTaskAnchor>, ReviewThreadError> {
    let Some(anchor) = anchor else {
        return Ok(None);
    };
    let Some(object) = anchor.as_object() else {
        return Err(ReviewThreadError::InvalidInput(
            "review note anchor must be an object".to_owned(),
        ));
    };

    let file = string_field(object, "file")?;
    let hunk_id = string_field(object, "hunkId")?;
    let line = line_field(object)?;
    if (line.is_some() || hunk_id.is_some()) && file.is_none() {
        return Err(ReviewThreadError::InvalidInput(
            "review note -l/-k require -f <file>".to_owned(),
        ));
    }
    if file.is_none() && line.is_none() && hunk_id.is_none() {
        return Ok(None);
    }

    let mut normalized = Map::new();
    if let Some(file) = file {
        normalized.insert("file".to_owned(), Value::String(file));
    }
    if let Some(line) = line {
        normalized.insert("line".to_owned(), json_number_value(line)?);
    }
    if let Some(hunk_id) = hunk_id {
        normalized.insert("hunkId".to_owned(), Value::String(hunk_id));
    }
    Ok(Some(Value::Object(normalized)))
}

#[derive(Clone, Copy)]
enum OwnedMutation {
    Release,
    Reply,
}

fn mutate_owned_task(
    input: TaskMutationInput,
    mutation: OwnedMutation,
) -> Result<ReviewTask, ReviewThreadError> {
    let _writer = acquire_review_writer_guard(&input.workspace_dir, &input.session_id)?;
    let session = require_session(&input.workspace_dir, &input.session_id)?;
    assert_if_match(session.manifest.rev, input.if_match_rev)?;
    let timestamp = event_timestamp(input.now)?;
    let task_id = sanitize_task_id(&input.task_id)?;
    let task = projected_task(&input.workspace_dir, &input.session_id, &task_id)?;
    if task.status != ReviewTaskStatus::Active || task.claimed_by.is_none() {
        return Err(ReviewThreadError::State);
    }

    let mut event = base_event(
        match mutation {
            OwnedMutation::Release => "task.released",
            OwnedMutation::Reply => "task.replied",
        },
        &timestamp,
        &task_id,
        session.manifest.rev,
    );
    event.insert(
        "actor".to_owned(),
        Value::String(actor_or_default(input.actor.as_deref(), "agent")),
    );
    match mutation {
        OwnedMutation::Release => {
            let reason = nullish_text(input.reason.as_deref(), input.message.as_deref());
            if reason.is_empty() {
                return Err(ReviewThreadError::InvalidInput(
                    "review task release requires -m <reason>".to_owned(),
                ));
            }
            event.insert("reason".to_owned(), Value::String(reason.clone()));
            event.insert("message".to_owned(), Value::String(reason));
        }
        OwnedMutation::Reply => {
            let message = trim_ecmascript(input.message.as_deref().unwrap_or(""));
            if message.is_empty() {
                return Err(ReviewThreadError::InvalidInput(
                    "review task reply requires -m <text>".to_owned(),
                ));
            }
            event.insert("message".to_owned(), Value::String(message.to_owned()));
            event.insert("body".to_owned(), Value::String(message.to_owned()));
            event.insert("role".to_owned(), Value::String("agent".to_owned()));
            event.insert(
                "messageId".to_owned(),
                Value::String(mint_message_id(&timestamp, "a")),
            );
        }
    }

    commit_event(
        &session,
        &input.workspace_dir,
        &input.session_id,
        event,
        &timestamp,
    )?;
    projected_task(&input.workspace_dir, &input.session_id, &task_id)
}

#[derive(Clone, Copy)]
enum TerminalMutation {
    Resolve,
    Abandon,
}

fn mutate_terminal_task(
    input: TaskMutationInput,
    mutation: TerminalMutation,
) -> Result<ReviewTask, ReviewThreadError> {
    let _writer = acquire_review_writer_guard(&input.workspace_dir, &input.session_id)?;
    let session = require_session(&input.workspace_dir, &input.session_id)?;
    assert_if_match(session.manifest.rev, input.if_match_rev)?;
    let timestamp = event_timestamp(input.now)?;
    let task_id = sanitize_task_id(&input.task_id)?;
    let task = projected_task(&input.workspace_dir, &input.session_id, &task_id)?;
    if task.status != ReviewTaskStatus::Active {
        return Err(ReviewThreadError::State);
    }

    let mut event = base_event(
        match mutation {
            TerminalMutation::Resolve => "task.resolved",
            TerminalMutation::Abandon => "task.abandoned",
        },
        &timestamp,
        &task_id,
        session.manifest.rev,
    );
    event.insert(
        "actor".to_owned(),
        Value::String(actor_or_default(input.actor.as_deref(), "agent")),
    );
    let message = trim_ecmascript(input.message.as_deref().unwrap_or(""));
    if !message.is_empty() {
        event.insert("message".to_owned(), Value::String(message.to_owned()));
    }
    if matches!(mutation, TerminalMutation::Abandon) {
        let reason = nullish_text(input.reason.as_deref(), input.message.as_deref());
        if !reason.is_empty() {
            event.insert("reason".to_owned(), Value::String(reason));
        }
    }

    commit_event(
        &session,
        &input.workspace_dir,
        &input.session_id,
        event,
        &timestamp,
    )?;
    projected_task(&input.workspace_dir, &input.session_id, &task_id)
}

fn require_session(
    workspace_dir: &std::path::Path,
    session_id: &str,
) -> Result<ReviewSessionSnapshot, ReviewThreadError> {
    match read_review_session(workspace_dir, session_id) {
        Ok(Some(snapshot)) => Ok(snapshot),
        Ok(None) => Err(ReviewThreadError::NotFound),
        Err(error) => Err(ReviewThreadError::Session(error)),
    }
}

fn project_tasks(
    workspace_dir: &std::path::Path,
    session_id: &str,
) -> Result<Vec<ReviewTask>, ReviewThreadError> {
    super::events::list_review_tasks(super::events::ListReviewTasksInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.to_owned(),
        state: None,
    })
    .map_err(ReviewThreadError::Projection)
}

fn projected_task(
    workspace_dir: &std::path::Path,
    session_id: &str,
    task_id: &str,
) -> Result<ReviewTask, ReviewThreadError> {
    project_tasks(workspace_dir, session_id)?
        .into_iter()
        .find(|task| task.task_id == task_id)
        .ok_or(ReviewThreadError::NotFound)
}

fn commit_event(
    session: &ReviewSessionSnapshot,
    workspace_dir: &std::path::Path,
    session_id: &str,
    event: Map<String, Value>,
    timestamp: &str,
) -> Result<(), ReviewThreadError> {
    append_event(&session.dir.join("journal.ndjson"), Value::Object(event))?;
    let tasks = project_tasks(workspace_dir, session_id)?;
    let open_task_count = tasks
        .iter()
        .filter(|task| task.status == ReviewTaskStatus::Active)
        .count() as u64;
    update_manifest(session, open_task_count, timestamp)
}

fn append_event(path: &std::path::Path, event: Value) -> Result<(), ReviewThreadError> {
    let mut bytes = serde_json::to_vec(&event).map_err(|source| ReviewThreadError::Json {
        path: path.to_path_buf(),
        source,
    })?;
    bytes.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|source| ReviewThreadError::Io {
            operation: "open review task journal",
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(&bytes)
        .map_err(|source| ReviewThreadError::Io {
            operation: "append review task journal",
            path: path.to_path_buf(),
            source,
        })
}

fn update_manifest(
    session: &ReviewSessionSnapshot,
    open_task_count: u64,
    timestamp: &str,
) -> Result<(), ReviewThreadError> {
    let mut manifest = session.manifest.clone();
    manifest.open_task_count = open_task_count;
    manifest.updated_at = timestamp.to_owned();
    manifest.rev = manifest
        .rev
        .checked_add(1)
        .ok_or(ReviewThreadError::State)?;
    let path = session.dir.join("manifest.json");
    let mut bytes = serde_json::to_vec(&manifest).map_err(|source| ReviewThreadError::Json {
        path: path.clone(),
        source,
    })?;
    bytes.push(b'\n');
    fs::write(&path, bytes).map_err(|source| ReviewThreadError::Io {
        operation: "write review session manifest",
        path,
        source,
    })
}

fn base_event(
    event_type: &str,
    timestamp: &str,
    task_id: &str,
    revision: u64,
) -> Map<String, Value> {
    let mut event = Map::new();
    event.insert("schemaVersion".to_owned(), Value::from(1_u64));
    event.insert("type".to_owned(), Value::String(event_type.to_owned()));
    event.insert("ts".to_owned(), Value::String(timestamp.to_owned()));
    event.insert("taskId".to_owned(), Value::String(task_id.to_owned()));
    event.insert("rev".to_owned(), Value::from(revision));
    event
}

fn assert_if_match(
    current_revision: u64,
    expected_revision: Option<u64>,
) -> Result<(), ReviewThreadError> {
    if expected_revision.is_some_and(|expected| expected != current_revision) {
        return Err(ReviewThreadError::Conflict);
    }
    Ok(())
}

fn event_timestamp(now: Option<String>) -> Result<String, ReviewThreadError> {
    match now {
        Some(now) => Ok(now),
        None => current_timestamp().map_err(ReviewThreadError::Session),
    }
}

fn actor_or_default(actor: Option<&str>, default: &str) -> String {
    let actor = actor.map(trim_ecmascript).unwrap_or("");
    if actor.is_empty() {
        default.to_owned()
    } else {
        actor.to_owned()
    }
}

fn nullish_text<'a>(first: Option<&'a str>, second: Option<&'a str>) -> String {
    trim_ecmascript(first.or(second).unwrap_or("")).to_owned()
}

fn sanitize_task_id(task_id: &str) -> Result<String, ReviewThreadError> {
    let mut sanitized = String::new();
    let mut disallowed = false;
    for character in trim_ecmascript(task_id).chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
            sanitized.push(character);
            disallowed = false;
        } else if !disallowed {
            sanitized.push('-');
            disallowed = true;
        }
    }
    if sanitized.is_empty() {
        Err(ReviewThreadError::InvalidInput(
            "review task id is required".to_owned(),
        ))
    } else {
        Ok(sanitized)
    }
}

fn mint_task_id(timestamp: &str) -> String {
    format!("t-{}-{}", timestamp_digits(timestamp, 14), random_suffix(4))
}

fn mint_message_id(timestamp: &str, prefix: &str) -> String {
    format!(
        "{prefix}-{}-{}",
        timestamp_digits(timestamp, 17),
        random_suffix(3)
    )
}

fn timestamp_digits(timestamp: &str, count: usize) -> String {
    timestamp
        .chars()
        .filter(char::is_ascii_digit)
        .take(count)
        .collect()
}

fn random_suffix(length: u32) -> String {
    let radix = 36_u128.pow(length);
    let mut value = Uuid::new_v4().as_u128() % radix;
    let mut digits = vec!['0'; length as usize];
    for index in (0..length as usize).rev() {
        let digit = (value % 36) as u8;
        digits[index] = match digit {
            0..=9 => (b'0' + digit) as char,
            _ => (b'a' + digit - 10) as char,
        };
        value /= 36;
    }
    digits.into_iter().collect()
}

fn string_field(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, ReviewThreadError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let value = trim_ecmascript(value);
            Ok((!value.is_empty()).then(|| value.to_owned()))
        }
        Some(_) => Err(ReviewThreadError::InvalidInput(format!(
            "review note anchor {key} must be a string"
        ))),
    }
}

fn line_field(object: &Map<String, Value>) -> Result<Option<f64>, ReviewThreadError> {
    let Some(value) = object.get("line") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    if value
        .as_str()
        .is_some_and(|text| trim_ecmascript(text).is_empty())
    {
        return Ok(None);
    }
    let parsed = number_value(value).ok_or_else(|| {
        ReviewThreadError::InvalidInput("review note line must be a positive integer".to_owned())
    })?;
    if !parsed.is_finite() || parsed < 1.0 || parsed.fract() != 0.0 {
        return Err(ReviewThreadError::InvalidInput(
            "review note line must be a positive integer".to_owned(),
        ));
    }
    Ok(Some(parsed))
}

fn json_number_value(value: f64) -> Result<Value, ReviewThreadError> {
    if value <= u64::MAX as f64 {
        let integer = value as u64;
        if integer as f64 == value {
            return Ok(Value::Number(Number::from(integer)));
        }
    }
    Number::from_f64(value).map(Value::Number).ok_or_else(|| {
        ReviewThreadError::InvalidInput("review note line must be a positive integer".to_owned())
    })
}

fn trim_ecmascript(value: &str) -> &str {
    value.trim_matches(is_ecmascript_whitespace)
}

fn matches_state_filter(task: &ReviewTask, allowed: &[ReviewTaskState]) -> bool {
    allowed.iter().any(|state| match state {
        ReviewTaskState::Active => task.status == ReviewTaskStatus::Active,
        ReviewTaskState::Resolved => task.status == ReviewTaskStatus::Resolved,
        ReviewTaskState::Abandoned => task.status == ReviewTaskStatus::Abandoned,
        ReviewTaskState::Waiting => task.queue == ReviewQueueState::Waiting,
        ReviewTaskState::Claimed => task.queue == ReviewQueueState::Claimed,
        ReviewTaskState::Idle => task.queue == ReviewQueueState::Idle,
        ReviewTaskState::Replied => {
            task.status == ReviewTaskStatus::Active
                && task.last_role == Some(ReviewMessageRole::Agent)
        }
    })
}

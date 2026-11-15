use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;

use icu_collator::{options::CollatorOptions, CollatorBorrowed, CollatorPreferences};
use icu_locale::Locale;
use ryu_js::Buffer;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sys_locale::get_locale;

use crate::review_sessions::{is_ecmascript_whitespace, read_review_session, ReviewSessionError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListReviewTasksInput {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub state: Option<Vec<ReviewTaskState>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewTaskStatus {
    Active,
    Resolved,
    Abandoned,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewTaskState {
    Active,
    Resolved,
    Abandoned,
    Waiting,
    Claimed,
    Idle,
    Replied,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewQueueState {
    Waiting,
    Claimed,
    Idle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewMessageRole {
    Human,
    Agent,
}

pub type ReviewTaskAnchor = Value;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThreadMessage {
    pub message_id: String,
    pub ts: String,
    pub role: ReviewMessageRole,
    pub actor: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewTask {
    pub task_id: String,
    pub thread_id: String,
    pub status: ReviewTaskStatus,
    pub state: ReviewTaskState,
    pub queue: ReviewQueueState,
    pub needs_agent: bool,
    pub messages: Vec<ReviewThreadMessage>,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_role: Option<ReviewMessageRole>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_reason: Option<String>,
}

#[derive(Debug)]
pub enum ReviewTaskError {
    NotFound(String),
    Session(ReviewSessionError),
    Collation(String),
    Io {
        operation: &'static str,
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for ReviewTaskError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(message) => formatter.write_str(message),
            Self::Session(source) => source.fmt(formatter),
            Self::Collation(message) => write!(
                formatter,
                "could not initialize review task collation: {message}"
            ),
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

impl std::error::Error for ReviewTaskError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Session(source) => Some(source),
            Self::Io { source, .. } => Some(source),
            Self::NotFound(_) | Self::Collation(_) => None,
        }
    }
}

impl From<ReviewSessionError> for ReviewTaskError {
    fn from(source: ReviewSessionError) -> Self {
        Self::Session(source)
    }
}

pub fn list_review_tasks(input: ListReviewTasksInput) -> Result<Vec<ReviewTask>, ReviewTaskError> {
    let session = match read_review_session(&input.workspace_dir, &input.session_id) {
        Ok(Some(session)) => session,
        Ok(None) => {
            return Err(ReviewTaskError::NotFound(format!(
                "review session not found: {}",
                input.session_id
            )))
        }
        Err(source) => return Err(ReviewTaskError::Session(source)),
    };

    let journal_path = session.dir.join("journal.ndjson");
    let events = read_journal_events(&journal_path)?;
    let mut tasks = project_tasks(&events);
    if tasks.len() > 1 {
        let collator = task_collator()?;
        tasks.sort_by(|left, right| {
            collator
                .compare(&left.created_at, &right.created_at)
                .then_with(|| collator.compare(&left.task_id, &right.task_id))
        });
    }
    if let Some(allowed) = input.state {
        tasks.retain(|task| matches_state_filter(task, &allowed));
    }
    Ok(tasks)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReviewTaskEventType {
    Created,
    Message,
    Claimed,
    Released,
    Replied,
    Resolved,
    Abandoned,
}

#[derive(Clone, Debug)]
struct ReviewTaskEvent {
    event_type: ReviewTaskEventType,
    ts: String,
    task_id: String,
    actor: Option<String>,
    role: Option<ReviewMessageRole>,
    message_id: Option<String>,
    message: Option<String>,
    reason: Option<String>,
    body: Option<String>,
    anchor: Option<Value>,
}

fn read_journal_events(path: &std::path::Path) -> Result<Vec<ReviewTaskEvent>, ReviewTaskError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(ReviewTaskError::Io {
                operation: "read review task journal events",
                path: path.to_path_buf(),
                source,
            })
        }
    };
    let contents = String::from_utf8_lossy(&bytes);
    Ok(contents
        .split('\n')
        .filter_map(parse_journal_event)
        .collect())
}

fn parse_journal_event(line: &str) -> Option<ReviewTaskEvent> {
    if !line
        .chars()
        .any(|character| !is_ecmascript_whitespace(character))
    {
        return None;
    }
    let value = serde_json::from_str::<Value>(line).ok()?;
    let object = value.as_object()?;
    let schema_version = object.get("schemaVersion")?.as_f64()?;
    if schema_version != 1.0 {
        return None;
    }
    let event_type = match object.get("type")?.as_str()? {
        "task.created" => ReviewTaskEventType::Created,
        "task.message" => ReviewTaskEventType::Message,
        "task.claimed" => ReviewTaskEventType::Claimed,
        "task.released" => ReviewTaskEventType::Released,
        "task.replied" => ReviewTaskEventType::Replied,
        "task.resolved" => ReviewTaskEventType::Resolved,
        "task.abandoned" => ReviewTaskEventType::Abandoned,
        _ => return None,
    };
    let task_id = object.get("taskId")?.as_str()?;
    if task_id.is_empty() {
        return None;
    }
    let role = match object.get("role").and_then(Value::as_str) {
        Some("human") => Some(ReviewMessageRole::Human),
        Some("agent") => Some(ReviewMessageRole::Agent),
        _ => None,
    };
    let anchor = object.get("anchor").and_then(|anchor| {
        (!anchor.is_null() && (anchor.is_object() || anchor.is_array())).then(|| anchor.clone())
    });
    Some(ReviewTaskEvent {
        event_type,
        ts: javascript_string(object.get("ts")),
        task_id: task_id.to_owned(),
        actor: runtime_string(object.get("actor")),
        role,
        message_id: runtime_string(object.get("messageId")),
        message: runtime_string(object.get("message")),
        reason: runtime_string(object.get("reason")),
        body: runtime_string(object.get("body")),
        anchor,
    })
}

fn runtime_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

fn javascript_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) => {
            let number = value
                .as_f64()
                .or_else(|| value.to_string().parse::<f64>().ok());
            let Some(number) = number else {
                return value.to_string();
            };
            if number.is_infinite() {
                return if number.is_sign_negative() {
                    "-Infinity".to_owned()
                } else {
                    "Infinity".to_owned()
                };
            }
            if number.is_nan() {
                return "NaN".to_owned();
            }
            let mut buffer = Buffer::new();
            buffer.format(number).to_owned()
        }
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| {
                if value.is_null() {
                    String::new()
                } else {
                    javascript_string(Some(value))
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

pub(crate) fn task_collator() -> Result<CollatorBorrowed<'static>, ReviewTaskError> {
    let locale_name = get_locale()
        .ok_or_else(|| ReviewTaskError::Collation("host locale is unavailable".to_owned()))?;
    let locale = locale_name.parse::<Locale>().map_err(|error| {
        ReviewTaskError::Collation(format!("invalid host locale {locale_name:?}: {error:?}"))
    })?;
    let preferences: CollatorPreferences = locale.into();
    CollatorBorrowed::try_new(preferences, CollatorOptions::default())
        .map_err(|error| ReviewTaskError::Collation(format!("collator setup failed: {error:?}")))
}

fn project_tasks(events: &[ReviewTaskEvent]) -> Vec<ReviewTask> {
    let mut tasks = Vec::new();
    let mut task_indexes = HashMap::new();
    for event in events {
        if event.event_type == ReviewTaskEventType::Created {
            let body = if event.body.is_some() {
                event.body.clone().unwrap_or_default()
            } else {
                event.message.clone().unwrap_or_default()
            };
            let actor = event
                .actor
                .as_deref()
                .map(trim_ecmascript)
                .filter(|actor| !actor.is_empty())
                .unwrap_or("human")
                .to_owned();
            let message_id = event
                .message_id
                .clone()
                .unwrap_or_else(|| format!("{}-m0", event.task_id));
            let mut task = ReviewTask {
                task_id: event.task_id.clone(),
                thread_id: event.task_id.clone(),
                status: ReviewTaskStatus::Active,
                state: ReviewTaskState::Waiting,
                queue: ReviewQueueState::Waiting,
                needs_agent: true,
                messages: vec![ReviewThreadMessage {
                    message_id,
                    ts: event.ts.clone(),
                    role: ReviewMessageRole::Human,
                    actor: actor.clone(),
                    body: body.clone(),
                }],
                body,
                created_at: event.ts.clone(),
                updated_at: event.ts.clone(),
                anchor: event.anchor.clone(),
                actor: Some(actor),
                claimed_by: None,
                claimed_at: None,
                last_message: None,
                last_role: None,
                last_reason: None,
            };
            finalize_task(&mut task);
            if let Some(index) = task_indexes.get(&event.task_id).copied() {
                tasks[index] = task;
            } else {
                task_indexes.insert(event.task_id.clone(), tasks.len());
                tasks.push(task);
            }
            continue;
        }

        let Some(index) = task_indexes.get(&event.task_id).copied() else {
            continue;
        };
        let task = &mut tasks[index];
        match event.event_type {
            ReviewTaskEventType::Message => {
                let body = event
                    .message
                    .as_deref()
                    .or(event.body.as_deref())
                    .unwrap_or("")
                    .trim_matches(is_ecmascript_whitespace)
                    .to_owned();
                if body.is_empty() {
                    continue;
                }
                let role = match event.role {
                    Some(ReviewMessageRole::Agent) => ReviewMessageRole::Agent,
                    _ => ReviewMessageRole::Human,
                };
                let actor = event
                    .actor
                    .as_deref()
                    .map(trim_ecmascript)
                    .filter(|actor| !actor.is_empty())
                    .unwrap_or(match role {
                        ReviewMessageRole::Agent => "agent",
                        ReviewMessageRole::Human => "human",
                    })
                    .to_owned();
                let message_id = event
                    .message_id
                    .clone()
                    .unwrap_or_else(|| format!("{}-m{}", event.task_id, task.messages.len()));
                task.messages.push(ReviewThreadMessage {
                    message_id,
                    ts: event.ts.clone(),
                    role,
                    actor,
                    body,
                });
                if task.status != ReviewTaskStatus::Active {
                    task.status = ReviewTaskStatus::Active;
                    task.claimed_by = None;
                    task.claimed_at = None;
                    task.last_reason = None;
                }
                task.updated_at = event.ts.clone();
                finalize_task(task);
            }
            ReviewTaskEventType::Claimed => {
                if task.status == ReviewTaskStatus::Active {
                    task.claimed_by = Some(
                        event
                            .actor
                            .as_deref()
                            .map(trim_ecmascript)
                            .filter(|actor| !actor.is_empty())
                            .unwrap_or("agent")
                            .to_owned(),
                    );
                    task.claimed_at = Some(event.ts.clone());
                    task.last_reason = None;
                    task.updated_at = event.ts.clone();
                    finalize_task(task);
                }
            }
            ReviewTaskEventType::Released => {
                if task.status == ReviewTaskStatus::Active {
                    task.claimed_by = None;
                    task.claimed_at = None;
                    task.last_reason = event.reason.clone().or_else(|| event.message.clone());
                    task.updated_at = event.ts.clone();
                    finalize_task(task);
                }
            }
            ReviewTaskEventType::Replied => {
                let body = event
                    .message
                    .as_deref()
                    .or(event.body.as_deref())
                    .unwrap_or("")
                    .trim_matches(is_ecmascript_whitespace)
                    .to_owned();
                if !body.is_empty() {
                    let actor = event
                        .actor
                        .as_deref()
                        .map(trim_ecmascript)
                        .filter(|actor| !actor.is_empty())
                        .or(task.claimed_by.as_deref())
                        .unwrap_or("agent")
                        .to_owned();
                    let message_id = event
                        .message_id
                        .clone()
                        .unwrap_or_else(|| format!("{}-m{}", event.task_id, task.messages.len()));
                    task.messages.push(ReviewThreadMessage {
                        message_id,
                        ts: event.ts.clone(),
                        role: ReviewMessageRole::Agent,
                        actor,
                        body,
                    });
                }
                if event
                    .actor
                    .as_deref()
                    .is_some_and(|actor| !actor.is_empty())
                {
                    task.claimed_by = event.actor.clone();
                }
                if task.claimed_at.is_none() {
                    task.claimed_at = Some(event.ts.clone());
                }
                task.status = ReviewTaskStatus::Active;
                task.updated_at = event.ts.clone();
                finalize_task(task);
            }
            ReviewTaskEventType::Resolved => {
                task.status = ReviewTaskStatus::Resolved;
                task.claimed_by = None;
                task.claimed_at = None;
                if event
                    .message
                    .as_deref()
                    .is_some_and(|message| !message.is_empty())
                {
                    task.last_reason = None;
                }
                task.updated_at = event.ts.clone();
                finalize_task(task);
                if event
                    .message
                    .as_deref()
                    .is_some_and(|message| !message.is_empty())
                {
                    task.last_message = event.message.clone();
                }
            }
            ReviewTaskEventType::Abandoned => {
                task.status = ReviewTaskStatus::Abandoned;
                task.claimed_by = None;
                task.claimed_at = None;
                task.last_reason = event.reason.clone().or_else(|| event.message.clone());
                task.updated_at = event.ts.clone();
                finalize_task(task);
                if event
                    .message
                    .as_deref()
                    .is_some_and(|message| !message.is_empty())
                {
                    task.last_message = event.message.clone();
                }
            }
            ReviewTaskEventType::Created => unreachable!(),
        }
    }
    tasks
}

fn finalize_task(task: &mut ReviewTask) {
    let last = task.messages.last();
    let last_role = last.map(|message| message.role);
    let last_message = last
        .map(|message| message.body.clone())
        .or_else(|| task.last_message.clone());
    task.needs_agent = task.status == ReviewTaskStatus::Active
        && last_role == Some(ReviewMessageRole::Human)
        && task.claimed_by.is_none();
    task.queue = if task.status == ReviewTaskStatus::Active {
        if task.claimed_by.is_some() {
            ReviewQueueState::Claimed
        } else if task.needs_agent {
            ReviewQueueState::Waiting
        } else {
            ReviewQueueState::Idle
        }
    } else {
        ReviewQueueState::Idle
    };
    task.state = match task.status {
        ReviewTaskStatus::Active => match task.queue {
            ReviewQueueState::Waiting => ReviewTaskState::Waiting,
            ReviewQueueState::Claimed => ReviewTaskState::Claimed,
            ReviewQueueState::Idle => ReviewTaskState::Idle,
        },
        ReviewTaskStatus::Resolved => ReviewTaskState::Resolved,
        ReviewTaskStatus::Abandoned => ReviewTaskState::Abandoned,
    };
    task.body = if !task.body.is_empty() {
        task.body.clone()
    } else {
        task.messages
            .first()
            .map(|message| message.body.clone())
            .unwrap_or_default()
    };
    task.last_message = last_message.filter(|message| !message.is_empty());
    task.last_role = last_role;
    if task.actor.as_deref().is_some_and(str::is_empty) {
        task.actor = None;
    }
    if task.claimed_by.as_deref().is_some_and(str::is_empty) {
        task.claimed_by = None;
    }
    if task.claimed_at.as_deref().is_some_and(str::is_empty) {
        task.claimed_at = None;
    }
    if task.last_reason.as_deref().is_some_and(str::is_empty) {
        task.last_reason = None;
    }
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

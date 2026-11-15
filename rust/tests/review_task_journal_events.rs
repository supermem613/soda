use std::fs;
use std::path::{Path, PathBuf};

use git2::Repository;
use serde_json::{json, Value};
use soda_rs::review_sessions::{
    create_review_session, CreateReviewSessionInput, ReviewSessionSurface,
};
use soda_rs::task_journal::events::{
    list_review_tasks, ListReviewTasksInput, ReviewTask, ReviewTaskError, ReviewTaskState,
};
use soda_rs::task_journal::task_journal_path;
use uuid::Uuid;

fn session() -> (PathBuf, String) {
    let workspace_dir =
        std::env::temp_dir().join(format!("soda-review-task-events-{}", Uuid::new_v4()));
    let repo_root = workspace_dir.join("repo");
    fs::create_dir_all(&repo_root).expect("temporary repository should be created");
    Repository::init(&repo_root).expect("temporary repository should be initialized");
    let session_id = "sess-1".to_owned();
    let mut input = CreateReviewSessionInput::new(
        workspace_dir.clone(),
        repo_root.clone(),
        session_id.clone(),
        ReviewSessionSurface::Vdiff,
        repo_root,
    );
    input.now = Some("2026-08-14T10:00:00.000Z".to_owned());
    create_review_session(input).expect("review session should be created");
    (workspace_dir, session_id)
}

fn encoded(events: &[Value]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for event in events {
        bytes.extend(serde_json::to_vec(event).expect("event should encode"));
        bytes.push(b'\n');
    }
    bytes
}

fn write_events(workspace_dir: &Path, session_id: &str, events: &[Value]) {
    fs::write(
        task_journal_path(workspace_dir, session_id),
        encoded(events),
    )
    .expect("journal should be written");
}

fn input(
    workspace_dir: &Path,
    session_id: &str,
    state: Option<Vec<ReviewTaskState>>,
) -> ListReviewTasksInput {
    ListReviewTasksInput {
        workspace_dir: workspace_dir.to_path_buf(),
        session_id: session_id.to_owned(),
        state,
    }
}

fn projected(result: Result<Vec<ReviewTask>, ReviewTaskError>) -> Option<Value> {
    result
        .ok()
        .map(|tasks| serde_json::to_value(tasks).expect("tasks should encode"))
}

fn assert_projection(result: Result<Vec<ReviewTask>, ReviewTaskError>, expected: Value) {
    assert_eq!(
        projected(result),
        Some(expected),
        "review task list projection mismatch"
    );
}

fn summary(result: Result<Vec<ReviewTask>, ReviewTaskError>) -> Option<Value> {
    result.ok().map(|tasks| {
        json!(tasks
            .iter()
            .map(|task| json!({
                "taskId": &task.task_id,
                "status": task.status,
                "state": task.state,
                "queue": task.queue,
                "needsAgent": task.needs_agent,
            }))
            .collect::<Vec<_>>())
    })
}

#[test]
fn list_review_tasks_created_projection_skips_invalid_rows() {
    let (workspace_dir, session_id) = session();
    let mut bytes = b"{not-json\n".to_vec();
    bytes.extend(encoded(&[
        json!({"schemaVersion": 99, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "wrong"}),
        json!({"schemaVersion": 1, "type": "task.future", "ts": "2026-08-14T10:00:00.000Z", "taskId": "wrong"}),
        json!({"schemaVersion": 1, "type": "task.message", "ts": "2026-08-14T10:00:00.000Z", "taskId": "orphan", "message": "skip"}),
        json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:01:00.000Z", "taskId": "t-1", "actor": " reviewer ", "messageId": "m-1", "body": "fix the null check", "anchor": {"file": "src/a.ts", "line": 12, "futureField": {"nested": true}}}),
        json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:02:00.000Z", "taskId": "t-2", "actor": 12, "body": 12, "message": "fallback body", "anchor": "invalid"}),
    ]));
    bytes.extend_from_slice(&[0xff, b'\n']);
    fs::write(task_journal_path(&workspace_dir, &session_id), bytes)
        .expect("journal should be written");
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_projection(
        result,
        json!([{
            "taskId": "t-1", "threadId": "t-1", "status": "active", "state": "waiting",
            "queue": "waiting", "needsAgent": true,
            "messages": [{"messageId": "m-1", "ts": "2026-08-14T10:01:00.000Z", "role": "human", "actor": "reviewer", "body": "fix the null check"}],
            "body": "fix the null check", "createdAt": "2026-08-14T10:01:00.000Z",
            "updatedAt": "2026-08-14T10:01:00.000Z", "anchor": {"file": "src/a.ts", "line": 12, "futureField": {"nested": true}},
            "actor": "reviewer", "lastMessage": "fix the null check", "lastRole": "human"
        }, {
            "taskId": "t-2", "threadId": "t-2", "status": "active", "state": "waiting",
            "queue": "waiting", "needsAgent": true,
            "messages": [{"messageId": "t-2-m0", "ts": "2026-08-14T10:02:00.000Z", "role": "human", "actor": "human", "body": "fallback body"}],
            "body": "fallback body", "createdAt": "2026-08-14T10:02:00.000Z",
            "updatedAt": "2026-08-14T10:02:00.000Z", "actor": "human",
            "lastMessage": "fallback body", "lastRole": "human"
        }]),
    );
}

#[test]
fn list_review_tasks_replays_message_claim_release_reply_resolve_abandon() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:01:00.000Z", "taskId": "t-1", "actor": "reviewer", "messageId": "m-0", "body": "first"}),
            json!({"schemaVersion": 1, "type": "task.message", "ts": "2026-08-14T10:02:00.000Z", "taskId": "t-1", "actor": "reviewer", "role": "human", "messageId": "m-1", "message": "follow up"}),
            json!({"schemaVersion": 1, "type": "task.claimed", "ts": "2026-08-14T10:03:00.000Z", "taskId": "t-1", "actor": "agent-a"}),
            json!({"schemaVersion": 1, "type": "task.released", "ts": "2026-08-14T10:04:00.000Z", "taskId": "t-1", "reason": "need more context"}),
            json!({"schemaVersion": 1, "type": "task.replied", "ts": "2026-08-14T10:05:00.000Z", "taskId": "t-1", "actor": "agent-a", "messageId": "m-2", "message": " answer "}),
            json!({"schemaVersion": 1, "type": "task.resolved", "ts": "2026-08-14T10:06:00.000Z", "taskId": "t-1", "message": "done"}),
            json!({"schemaVersion": 1, "type": "task.message", "ts": "2026-08-14T10:07:00.000Z", "taskId": "t-1", "actor": " reviewer ", "role": "bot", "messageId": "m-3", "message": " reopened "}),
            json!({"schemaVersion": 1, "type": "task.abandoned", "ts": "2026-08-14T10:08:00.000Z", "taskId": "t-1", "reason": "out of scope", "message": "out of scope"}),
        ],
    );
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_projection(
        result,
        json!([{
            "taskId": "t-1", "threadId": "t-1", "status": "abandoned", "state": "abandoned",
            "queue": "idle", "needsAgent": false,
            "messages": [
                {"messageId": "m-0", "ts": "2026-08-14T10:01:00.000Z", "role": "human", "actor": "reviewer", "body": "first"},
                {"messageId": "m-1", "ts": "2026-08-14T10:02:00.000Z", "role": "human", "actor": "reviewer", "body": "follow up"},
                {"messageId": "m-2", "ts": "2026-08-14T10:05:00.000Z", "role": "agent", "actor": "agent-a", "body": "answer"},
                {"messageId": "m-3", "ts": "2026-08-14T10:07:00.000Z", "role": "human", "actor": "reviewer", "body": "reopened"}
            ],
            "body": "first", "createdAt": "2026-08-14T10:01:00.000Z",
            "updatedAt": "2026-08-14T10:08:00.000Z", "actor": "reviewer",
            "lastMessage": "out of scope", "lastRole": "human", "lastReason": "out of scope"
        }]),
    );
}

#[test]
fn list_review_tasks_orders_and_filters_states() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "b", "body": "b"}),
            json!({"schemaVersion": 1, "type": "task.claimed", "ts": "2026-08-14T10:00:01.000Z", "taskId": "b", "actor": "agent"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "a", "body": "a"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:01:00.000Z", "taskId": "c", "body": "c"}),
            json!({"schemaVersion": 1, "type": "task.claimed", "ts": "2026-08-14T10:01:01.000Z", "taskId": "c", "actor": "agent"}),
            json!({"schemaVersion": 1, "type": "task.replied", "ts": "2026-08-14T10:01:02.000Z", "taskId": "c", "actor": "agent", "message": "reply"}),
            json!({"schemaVersion": 1, "type": "task.released", "ts": "2026-08-14T10:01:03.000Z", "taskId": "c", "reason": "later"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:02:00.000Z", "taskId": "d", "body": "d"}),
            json!({"schemaVersion": 1, "type": "task.resolved", "ts": "2026-08-14T10:02:01.000Z", "taskId": "d"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:03:00.000Z", "taskId": "e", "body": "e"}),
            json!({"schemaVersion": 1, "type": "task.abandoned", "ts": "2026-08-14T10:03:01.000Z", "taskId": "e"}),
        ],
    );
    let states = |state| summary(list_review_tasks(input(&workspace_dir, &session_id, state)));
    let actual = vec![
        states(None),
        states(Some(vec![ReviewTaskState::Active])),
        states(Some(vec![ReviewTaskState::Resolved])),
        states(Some(vec![ReviewTaskState::Abandoned])),
        states(Some(vec![ReviewTaskState::Waiting])),
        states(Some(vec![ReviewTaskState::Claimed])),
        states(Some(vec![ReviewTaskState::Idle])),
        states(Some(vec![ReviewTaskState::Replied])),
    ];
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        actual,
        vec![
            Some(
                json!([{"taskId":"a","status":"active","state":"waiting","queue":"waiting","needsAgent":true},{"taskId":"b","status":"active","state":"claimed","queue":"claimed","needsAgent":false},{"taskId":"c","status":"active","state":"idle","queue":"idle","needsAgent":false},{"taskId":"d","status":"resolved","state":"resolved","queue":"idle","needsAgent":false},{"taskId":"e","status":"abandoned","state":"abandoned","queue":"idle","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"a","status":"active","state":"waiting","queue":"waiting","needsAgent":true},{"taskId":"b","status":"active","state":"claimed","queue":"claimed","needsAgent":false},{"taskId":"c","status":"active","state":"idle","queue":"idle","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"d","status":"resolved","state":"resolved","queue":"idle","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"e","status":"abandoned","state":"abandoned","queue":"idle","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"a","status":"active","state":"waiting","queue":"waiting","needsAgent":true}])
            ),
            Some(
                json!([{"taskId":"b","status":"active","state":"claimed","queue":"claimed","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"c","status":"active","state":"idle","queue":"idle","needsAgent":false},{"taskId":"d","status":"resolved","state":"resolved","queue":"idle","needsAgent":false},{"taskId":"e","status":"abandoned","state":"abandoned","queue":"idle","needsAgent":false}])
            ),
            Some(
                json!([{"taskId":"c","status":"active","state":"idle","queue":"idle","needsAgent":false}])
            ),
        ],
        "review task list projection mismatch"
    );
}

#[test]
fn list_review_tasks_missing_journal_returns_empty() {
    let (workspace_dir, session_id) = session();
    fs::remove_file(task_journal_path(&workspace_dir, &session_id)).expect("journal should exist");
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_projection(result, json!([]));
}

#[test]
fn list_review_tasks_surfaces_journal_read_errors() {
    let (workspace_dir, session_id) = session();
    let journal = task_journal_path(&workspace_dir, &session_id);
    fs::remove_file(&journal).expect("journal should exist");
    fs::create_dir_all(&journal).expect("journal directory should be created");
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert!(
        matches!(
            result,
            Err(ReviewTaskError::Io {
                operation: "read review task journal events",
                ..
            })
        ),
        "review task list projection mismatch"
    );
}

#[test]
fn list_review_tasks_missing_session_returns_not_found() {
    let workspace_dir =
        std::env::temp_dir().join(format!("soda-review-task-events-{}", Uuid::new_v4()));
    fs::create_dir_all(&workspace_dir).expect("temporary workspace should be created");
    let result = list_review_tasks(input(&workspace_dir, "missing-session", None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert!(
        matches!(result, Err(ReviewTaskError::NotFound(message)) if message == "review session not found: missing-session"),
        "review task list projection mismatch"
    );
}

#[test]
fn list_review_tasks_replied_preserves_nel() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "t-nel", "actor": "reviewer", "messageId": "m-0", "body": "first"}),
            json!({"schemaVersion": 1, "type": "task.claimed", "ts": "2026-08-14T10:01:00.000Z", "taskId": "t-nel", "actor": "agent-a"}),
            json!({"schemaVersion": 1, "type": "task.replied", "ts": "2026-08-14T10:02:00.000Z", "taskId": "t-nel", "actor": "agent-a", "messageId": "m-1", "message": "\u{feff}\u{0085}answer\u{0085}\u{feff}"}),
        ],
    );
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        projected(result),
        Some(json!([{
            "taskId": "t-nel", "threadId": "t-nel", "status": "active", "state": "claimed",
            "queue": "claimed", "needsAgent": false,
            "messages": [
                {"messageId": "m-0", "ts": "2026-08-14T10:00:00.000Z", "role": "human", "actor": "reviewer", "body": "first"},
                {"messageId": "m-1", "ts": "2026-08-14T10:02:00.000Z", "role": "agent", "actor": "agent-a", "body": "\u{0085}answer\u{0085}"}
            ],
            "body": "first", "createdAt": "2026-08-14T10:00:00.000Z",
            "updatedAt": "2026-08-14T10:02:00.000Z", "actor": "reviewer",
            "claimedBy": "agent-a", "claimedAt": "2026-08-14T10:01:00.000Z",
            "lastMessage": "\u{0085}answer\u{0085}", "lastRole": "agent"
        }])),
        "ECMAScript trim must preserve U+0085"
    );
}

#[test]
fn list_review_tasks_duplicate_created_replaces_prior_projection() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "duplicate", "actor": "first", "messageId": "old-m", "body": "old"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:01:00.000Z", "taskId": "duplicate", "actor": "second", "messageId": "new-m", "body": "new"}),
            json!({"schemaVersion": 1, "type": "task.message", "ts": "2026-08-14T10:02:00.000Z", "taskId": "duplicate", "actor": "reviewer", "role": "human", "messageId": "later-m", "message": "later"}),
        ],
    );
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_projection(
        result,
        json!([{
            "taskId": "duplicate", "threadId": "duplicate", "status": "active", "state": "waiting",
            "queue": "waiting", "needsAgent": true,
            "messages": [
                {"messageId": "new-m", "ts": "2026-08-14T10:01:00.000Z", "role": "human", "actor": "second", "body": "new"},
                {"messageId": "later-m", "ts": "2026-08-14T10:02:00.000Z", "role": "human", "actor": "reviewer", "body": "later"}
            ],
            "body": "new", "createdAt": "2026-08-14T10:01:00.000Z",
            "updatedAt": "2026-08-14T10:02:00.000Z", "actor": "second",
            "lastMessage": "later", "lastRole": "human"
        }]),
    );
}

#[test]
fn list_review_tasks_equal_time_ids_follow_node_locale_compare() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "Z", "body": "Z"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "z", "body": "z"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "B", "body": "B"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "b", "body": "b"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "A", "body": "A"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "a", "body": "a"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "9", "body": "9"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "0", "body": "0"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": ".", "body": "."}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "-", "body": "-"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": "2026-08-14T10:00:00.000Z", "taskId": "_", "body": "_"}),
        ],
    );
    let actual = summary(list_review_tasks(input(&workspace_dir, &session_id, None)));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        actual,
        Some(json!([
            {"taskId": "_", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "-", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": ".", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "0", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "9", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "a", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "A", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "b", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "B", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "z", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
            {"taskId": "Z", "status": "active", "state": "waiting", "queue": "waiting", "needsAgent": true},
        ])),
        "Node localeCompare ordering mismatch"
    );
}

#[test]
fn list_review_tasks_unicode_ids_follow_node_locale_compare() {
    let (workspace_dir, session_id) = session();
    let task_ids = [
        "ä", "z", "a", "A", "å", "Å", "é", "e", "E", "æ", "ae", "ß", "ss",
    ];
    let events = task_ids
        .iter()
        .map(|task_id| {
            json!({
                "schemaVersion": 1,
                "type": "task.created",
                "ts": "2026-08-14T10:00:00.000Z",
                "taskId": task_id,
                "body": task_id
            })
        })
        .collect::<Vec<_>>();
    write_events(&workspace_dir, &session_id, &events);
    let actual = list_review_tasks(input(&workspace_dir, &session_id, None))
        .expect("review task list should be projected")
        .into_iter()
        .map(|task| task.task_id)
        .collect::<Vec<_>>();
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        actual,
        vec!["a", "A", "å", "Å", "ä", "ae", "æ", "e", "E", "é", "ss", "ß", "z"],
        "Unicode Node localeCompare ordering mismatch"
    );
}

#[test]
fn list_review_tasks_timestamp_coercion_uses_ecmascript_small_values() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": -0.0_f64, "taskId": "negative-zero", "body": "negative-zero"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": 1e-6_f64, "taskId": "micro", "body": "micro"}),
        ],
    );
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    let tasks = result.expect("review task list should be projected");
    let actual = ["negative-zero", "micro"].into_iter().map(|task_id| {
        let task = tasks.iter().find(|task| task.task_id == task_id).expect("task should exist");
        json!({"taskId": task.task_id, "createdAt": task.created_at, "updatedAt": task.updated_at, "messageTs": task.messages[0].ts})
    }).collect::<Vec<_>>();
    assert_eq!(
        serde_json::Value::Array(actual),
        json!([
            {"taskId": "negative-zero", "createdAt": "0", "updatedAt": "0", "messageTs": "0"},
            {"taskId": "micro", "createdAt": "0.000001", "updatedAt": "0.000001", "messageTs": "0.000001"},
        ]),
        "String(raw.ts ?? '') timestamp coercion mismatch"
    );
}

#[test]
fn list_review_tasks_timestamp_coercion_uses_ecmascript_large_values() {
    let (workspace_dir, session_id) = session();
    write_events(
        &workspace_dir,
        &session_id,
        &[
            json!({"schemaVersion": 1, "type": "task.created", "ts": 1e20_f64, "taskId": "large-fixed", "body": "large-fixed"}),
            json!({"schemaVersion": 1, "type": "task.created", "ts": 1e21_f64, "taskId": "large-exponent", "body": "large-exponent"}),
        ],
    );
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    let tasks = result.expect("review task list should be projected");
    let actual = ["large-fixed", "large-exponent"].into_iter().map(|task_id| {
        let task = tasks.iter().find(|task| task.task_id == task_id).expect("task should exist");
        json!({"taskId": task.task_id, "createdAt": task.created_at, "updatedAt": task.updated_at, "messageTs": task.messages[0].ts})
    }).collect::<Vec<_>>();
    assert_eq!(
        serde_json::Value::Array(actual),
        json!([
            {"taskId": "large-fixed", "createdAt": "100000000000000000000", "updatedAt": "100000000000000000000", "messageTs": "100000000000000000000"},
            {"taskId": "large-exponent", "createdAt": "1e+21", "updatedAt": "1e+21", "messageTs": "1e+21"},
        ]),
        "String(raw.ts ?? '') timestamp coercion mismatch"
    );
}

#[test]
fn list_review_tasks_coerces_json_overflow_to_infinity() {
    let (workspace_dir, session_id) = session();
    fs::write(
        task_journal_path(&workspace_dir, &session_id),
        br#"{"schemaVersion":1,"type":"task.created","ts":1e400,"taskId":"overflow","body":"overflow"}
"#,
    )
    .expect("journal should be written");
    let result = list_review_tasks(input(&workspace_dir, &session_id, None));
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_projection(
        result,
        json!([{
            "taskId": "overflow", "threadId": "overflow", "status": "active", "state": "waiting",
            "queue": "waiting", "needsAgent": true,
            "messages": [{
                "messageId": "overflow-m0", "ts": "Infinity", "role": "human",
                "actor": "human", "body": "overflow"
            }],
            "body": "overflow", "createdAt": "Infinity", "updatedAt": "Infinity",
            "actor": "human", "lastMessage": "overflow", "lastRole": "human"
        }]),
    );
}

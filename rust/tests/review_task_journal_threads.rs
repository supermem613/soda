use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

use serde_json::json;
use soda_rs::review_sessions::{
    acquire_review_writer_guard, create_review_session, read_review_session,
    CreateReviewSessionInput, ReviewSessionError, ReviewSessionSurface,
};
use soda_rs::task_journal::threads::{
    abandon_review_task, claim_review_task, list_review_tasks, normalize_review_task_anchor,
    post_review_task, release_review_task, reply_review_task, resolve_review_task,
    ClaimReviewTaskInput, ListReviewTasksInput, PostReviewTaskInput, ReviewMessageRole,
    ReviewQueueState, ReviewTaskState, ReviewTaskStatus, ReviewThreadError, TaskMutationInput,
};
use uuid::Uuid;

fn temporary_workspace() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "soda-review-task-journal-threads-{}",
        Uuid::new_v4()
    ));
    fs::create_dir_all(&path).expect("temporary workspace should be created");
    git2::Repository::init(&path).expect("temporary git repository should be created");
    path
}

#[test]
fn review_thread_mutation_rejects_busy_writer_guard() {
    let workspace_dir = temporary_workspace();
    let session_id = "sess-lock";
    {
        create_review_session(CreateReviewSessionInput::new(
            &workspace_dir,
            &workspace_dir,
            session_id,
            ReviewSessionSurface::Vdiff,
            &workspace_dir,
        ))
        .expect("review session should be created");
        post_review_task(PostReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            body: "lock this thread".to_owned(),
            task_id: Some("t-lock".to_owned()),
            actor: Some("human".to_owned()),
            anchor: None,
            now: Some("2026-08-14T10:00:00.000Z".to_owned()),
        })
        .expect("review task should be posted");

        let guard = acquire_review_writer_guard(&workspace_dir, session_id)
            .expect("review writer guard should be acquired");
        let claimed = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: Some("t-lock".to_owned()),
            actor: Some("agent-a".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:01:00.000Z".to_owned()),
        });
        assert!(matches!(
            claimed,
            Err(ReviewThreadError::Session(
                ReviewSessionError::WriterBusy { .. }
            ))
        ));
        drop(guard);
    }
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
}

fn session_progress(workspace_dir: &PathBuf, session_id: &str) -> (u64, usize, u64) {
    let snapshot = read_review_session(workspace_dir, session_id)
        .expect("review session should be readable")
        .expect("review session should exist");
    let journal_events = match fs::read_to_string(snapshot.dir.join("journal.ndjson")) {
        Ok(contents) => contents
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count(),
        Err(error) if error.kind() == ErrorKind::NotFound => 0,
        Err(error) => panic!("review journal should be readable: {error}"),
    };
    (
        snapshot.manifest.rev,
        journal_events,
        snapshot.manifest.open_task_count,
    )
}

fn assert_single_append(
    workspace_dir: &PathBuf,
    session_id: &str,
    previous: (u64, usize, u64),
    expected_open_task_count: u64,
) -> (u64, usize, u64) {
    let current = session_progress(workspace_dir, session_id);
    assert_eq!(current.0, previous.0 + 1, "manifest rev must advance once");
    assert_eq!(
        current.1,
        previous.1 + 1,
        "journal event count must advance once"
    );
    assert_eq!(current.2, expected_open_task_count);
    current
}

#[test]
fn review_thread_anchor_and_conflict_contract() {
    let workspace_dir = temporary_workspace();
    {
        let normalized = normalize_review_task_anchor(Some(json!({
            "file": "\u{FEFF} src/a.ts \u{FEFF}",
            "line": "\u{FEFF} 12 \u{FEFF}",
            "hunkId": "\u{FEFF} hunk-1 \u{FEFF}",
            "ignored": "field"
        })))
        .expect("review anchor should normalize");
        assert_eq!(
            normalized,
            Some(json!({
                "file": "src/a.ts",
                "line": 12,
                "hunkId": "hunk-1"
            })),
            "review anchor fields must trim and coerce to the TypeScript shape"
        );

        assert_eq!(
            normalize_review_task_anchor(Some(json!({
                "file": "\u{FEFF} \u{FEFF}",
                "line": " \u{FEFF} ",
                "hunkId": "\u{FEFF} \u{FEFF}"
            })))
            .expect("empty review anchor should normalize"),
            None
        );
        assert!(normalize_review_task_anchor(Some(json!({
            "file": "src/a.ts",
            "line": "not-a-line"
        })))
        .is_err());
        assert!(normalize_review_task_anchor(Some(json!({
            "file": "src/a.ts",
            "line": 0
        })))
        .is_err());
        assert!(normalize_review_task_anchor(Some(json!({"line": 12}))).is_err());
        assert!(normalize_review_task_anchor(Some(json!({"hunkId": "hunk-1"}))).is_err());

        create_review_session(CreateReviewSessionInput::new(
            &workspace_dir,
            &workspace_dir,
            "sess-anchor",
            ReviewSessionSurface::Vdiff,
            &workspace_dir,
        ))
        .expect("review session should be created");
        let conflict = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: "sess-anchor".to_owned(),
            task_id: Some("t-anchor".to_owned()),
            actor: Some("agent-a".to_owned()),
            if_match_rev: Some(1),
            now: None,
        });
        assert!(matches!(conflict, Err(ReviewThreadError::Conflict)));
    };
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
}

#[test]
fn review_thread_invalid_anchor_has_actionable_error() {
    let workspace_dir = temporary_workspace();
    {
        let line_error = normalize_review_task_anchor(Some(json!({
            "file": "src/a.ts",
            "line": 0
        })))
        .expect_err("invalid review note line should return an error");
        assert!(
            line_error
                .to_string()
                .contains("review note line must be a positive integer"),
            "invalid review-thread anchor must report an actionable validation error"
        );

        let file_error = normalize_review_task_anchor(Some(json!({"line": 12})))
            .expect_err("review note line without a file should return an error");
        assert!(file_error
            .to_string()
            .contains("review note -l/-k require -f <file>"));
    };
    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
}

#[test]
fn review_thread_lifecycle_preserves_transcript_queue_and_reopens() {
    let workspace_dir = temporary_workspace();
    let session_id = "sess-threads";
    let timestamp = "2026-08-14T10:01:00.000Z".to_owned();

    {
        create_review_session(CreateReviewSessionInput::new(
            &workspace_dir,
            &workspace_dir,
            session_id,
            ReviewSessionSurface::Vdiff,
            &workspace_dir,
        ))
        .expect("review session should be created");
        let mut progress = session_progress(&workspace_dir, session_id);
        assert_eq!(progress, (0, 0, 0));

        let created = post_review_task(PostReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            body: "fix the null check".to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("human".to_owned()),
            anchor: Some(json!({"file": "src/a.ts", "line": 12})),
            now: Some(timestamp.clone()),
        })
        .expect("opening review note should be posted");

        assert_eq!(created.status, ReviewTaskStatus::Active);
        assert_eq!(
            created.messages.len(),
            1,
            "new review thread must start with one human message"
        );
        assert_eq!(created.messages[0].role, ReviewMessageRole::Human);
        assert_eq!(created.messages[0].body, "fix the null check");
        assert_eq!(
            created.anchor,
            Some(json!({"file": "src/a.ts", "line": 12}))
        );
        assert_eq!(created.state, ReviewTaskState::Waiting);
        assert_eq!(created.queue, ReviewQueueState::Waiting);
        assert!(created.needs_agent);
        assert_eq!(created.task_id, "t-1");
        assert_eq!(
            read_review_session(&workspace_dir, session_id)
                .expect("review session should be readable")
                .expect("review session should exist")
                .manifest
                .open_task_count,
            1
        );
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let claimed = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("agent-a".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:02:00.000Z".to_owned()),
        })
        .expect("review task should be claimed");
        assert_eq!(claimed.state, ReviewTaskState::Claimed);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let replied = reply_review_task(TaskMutationInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: "t-1".to_owned(),
            actor: Some("agent-a".to_owned()),
            message: Some("patched and tested".to_owned()),
            reason: None,
            if_match_rev: None,
            now: Some("2026-08-14T10:03:00.000Z".to_owned()),
        })
        .expect("review task should accept an agent reply");
        assert_eq!(replied.messages.len(), 2);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let released_after_agent_reply = release_review_task(TaskMutationInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: "t-1".to_owned(),
            actor: Some("agent-a".to_owned()),
            message: None,
            reason: Some("need more context".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:04:00.000Z".to_owned()),
        })
        .expect("review task should be released");
        assert_eq!(released_after_agent_reply.queue, ReviewQueueState::Idle);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let noted = post_review_task(PostReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            body: "also cover the empty string".to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("human".to_owned()),
            anchor: Some(json!({
                "file": "src/invalid.ts",
                "line": "not-a-line"
            })),
            now: Some("2026-08-14T10:04:30.000Z".to_owned()),
        })
        .expect("human note should append to the active review task");
        assert_eq!(noted.messages.len(), 3);
        assert_eq!(noted.last_role, Some(ReviewMessageRole::Human));
        assert_eq!(
            noted.anchor,
            Some(json!({"file": "src/a.ts", "line": 12})),
            "an existing review thread must keep its original anchor"
        );
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let reclaimed = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("agent-b".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:04:45.000Z".to_owned()),
        })
        .expect("review task should be reclaimed");
        assert_eq!(reclaimed.queue, ReviewQueueState::Claimed);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let released_after_human_note = release_review_task(TaskMutationInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: "t-1".to_owned(),
            actor: Some("agent-b".to_owned()),
            message: None,
            reason: Some("need more context".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:05:00.000Z".to_owned()),
        })
        .expect("review task should be released after a human note");
        assert_eq!(released_after_human_note.queue, ReviewQueueState::Waiting);
        assert_eq!(released_after_human_note.state, ReviewTaskState::Waiting);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        let reclaimed_again = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("agent-c".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:05:15.000Z".to_owned()),
        })
        .expect("review task should be reclaimed after waiting");
        assert_eq!(reclaimed_again.claimed_by.as_deref(), Some("agent-c"));
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        resolve_review_task(TaskMutationInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: "t-1".to_owned(),
            actor: Some("human".to_owned()),
            message: Some("done".to_owned()),
            reason: None,
            if_match_rev: None,
            now: Some("2026-08-14T10:05:30.000Z".to_owned()),
        })
        .expect("review task should resolve");
        progress = assert_single_append(&workspace_dir, session_id, progress, 0);

        let reopened = post_review_task(PostReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            body: "one more edge case".to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("human".to_owned()),
            anchor: None,
            now: Some("2026-08-14T10:06:00.000Z".to_owned()),
        })
        .expect("human note should reopen the review task");
        assert_eq!(reopened.status, ReviewTaskStatus::Active);
        progress = assert_single_append(&workspace_dir, session_id, progress, 1);

        abandon_review_task(TaskMutationInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: "t-1".to_owned(),
            actor: Some("human".to_owned()),
            message: Some("out of scope".to_owned()),
            reason: Some("out of scope".to_owned()),
            if_match_rev: None,
            now: Some("2026-08-14T10:07:00.000Z".to_owned()),
        })
        .expect("review task should be abandoned");
        assert_single_append(&workspace_dir, session_id, progress, 0);

        let abandoned = list_review_tasks(ListReviewTasksInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            state: Some(vec![ReviewTaskState::Abandoned]),
        })
        .expect("review tasks should be filterable");
        assert_eq!(abandoned.len(), 1);

        let conflict = claim_review_task(ClaimReviewTaskInput {
            workspace_dir: workspace_dir.clone(),
            session_id: session_id.to_owned(),
            task_id: Some("t-1".to_owned()),
            actor: Some("agent-b".to_owned()),
            if_match_rev: Some(0),
            now: None,
        });
        assert!(matches!(conflict, Err(ReviewThreadError::Conflict)));

        let normalized = normalize_review_task_anchor(Some(json!({
            "file": "src/a.ts",
            "line": 12,
            "ignored": "field"
        })))
        .expect("review anchor should normalize");
        assert_eq!(normalized, Some(json!({"file": "src/a.ts", "line": 12})));
    };

    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
}

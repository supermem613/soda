use super::{project_inline_thread_summary, splice_chunk_revert};
use crate::review_export::{ReviewMessageRole, ReviewTask, ReviewTaskStatus, ReviewThreadMessage};
use soda_ui_contract::NativeNoteSide;

#[test]
fn splice_chunk_revert_handles_replace_insert_delete_and_guards() {
    let old = "a\nb\nc\nd\n";
    let new = "a\nB1\nB2\nc\nd\n";
    assert_eq!(
        splice_chunk_revert(old, new, 1, 2, 1, 3).unwrap(),
        "a\nb\nc\nd\n"
    );

    let inserted = "a\nextra\nb\n";
    assert_eq!(
        splice_chunk_revert("a\nb\n", inserted, 1, 1, 1, 2).unwrap(),
        "a\nb\n"
    );

    let deleted = "a\nc\n";
    assert_eq!(
        splice_chunk_revert("a\nb\nc\n", deleted, 1, 2, 1, 1).unwrap(),
        "a\nb\nc\n"
    );

    assert!(splice_chunk_revert(old, new, 2, 2, 1, 1).is_err());
    assert!(splice_chunk_revert(old, new, 0, 99, 0, 1).is_err());
    assert!(splice_chunk_revert("a\nb\n", "a\nb\n", 0, 1, 0, 1).is_err());
}

#[test]
fn project_inline_thread_summary_counts_open_notes_and_orders_current_file() {
    let make_task = |id: &str, file: &str, side: &str, start: u64, end: u64, status| ReviewTask {
        task_id: id.to_owned(),
        thread_id: id.to_owned(),
        status,
        anchor: Some(serde_json::json!({
            "file": file,
            "side": side,
            "startLine": start,
            "endLine": end,
        })),
        messages: vec![ReviewThreadMessage {
            message_id: format!("m-{id}"),
            ts: "2026-01-01T00:00:00Z".to_owned(),
            role: ReviewMessageRole::Human,
            actor: "human".to_owned(),
            body: format!("body-{id}"),
        }],
        body: format!("body-{id}"),
        created_at: "2026-01-01T00:00:00Z".to_owned(),
        updated_at: "2026-01-01T00:00:00Z".to_owned(),
        actor: Some("human".to_owned()),
        last_message: Some(format!("body-{id}")),
        last_role: Some(ReviewMessageRole::Human),
    };
    let tasks = vec![
        make_task("t2", "src/a.rs", "new", 10, 12, ReviewTaskStatus::Active),
        make_task("t1", "src/a.rs", "old", 3, 3, ReviewTaskStatus::Active),
        make_task("t3", "src/a.rs", "new", 5, 5, ReviewTaskStatus::Resolved),
        make_task("t4", "src/b.rs", "new", 1, 2, ReviewTaskStatus::Active),
    ];

    let (threads, open_count, per_file) = project_inline_thread_summary("src/a.rs", &tasks);
    assert_eq!(open_count, 3);
    assert_eq!(
        per_file,
        vec![("src/a.rs".to_owned(), 2), ("src/b.rs".to_owned(), 1)]
    );
    assert_eq!(threads.len(), 3);
    assert_eq!(threads[0].id, "t1");
    assert_eq!(threads[0].side, NativeNoteSide::Old);
    assert!(!threads[0].resolved);
    assert_eq!(threads[1].id, "t3");
    assert!(threads[1].resolved);
    assert_eq!(threads[2].id, "t2");
    assert_eq!(threads[2].start_line, 10);
    assert_eq!(threads[2].end_line, 12);
}

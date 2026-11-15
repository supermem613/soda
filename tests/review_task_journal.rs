use std::fs;

use soda_rs::review_sessions::ReviewSessionError;
use soda_rs::task_journal::{review_thread_revision, task_journal_path};
use uuid::Uuid;

#[test]
fn review_thread_revision_rejects_nonmissing_read_errors() {
    let workspace_dir =
        std::env::temp_dir().join(format!("soda-review-task-journal-{}", Uuid::new_v4()));
    let session_id = "revision-io";
    let journal_path = task_journal_path(&workspace_dir, session_id);
    fs::create_dir_all(&journal_path).expect("journal directory should be created");

    let result = review_thread_revision(&workspace_dir, session_id);

    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert!(
        matches!(
            result,
            Err(ReviewSessionError::Io {
                operation: "read review task journal revision",
                ..
            })
        ),
        "a directory journal should return an I/O error"
    );
}

#[test]
fn review_thread_revision_counts_nonempty_lines_and_defaults_missing_journal() {
    let workspace_dir =
        std::env::temp_dir().join(format!("soda-review-task-journal-{}", Uuid::new_v4()));
    let session_id = "revision-count";
    let journal_path = task_journal_path(&workspace_dir, session_id);

    let missing_revision = review_thread_revision(&workspace_dir, session_id).ok();
    fs::create_dir_all(
        journal_path
            .parent()
            .expect("journal path should have a parent"),
    )
    .expect("journal parent directory should be created");
    fs::write(
        &journal_path,
        "{\"event\":\"valid\"}\nmalformed\n\u{FEFF}\n\u{0085}\n   \n",
    )
    .expect("journal should be written");
    let populated_revision = review_thread_revision(&workspace_dir, session_id).ok();

    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        (missing_revision, populated_revision),
        (Some(0), Some(3)),
        "missing journals should be zero and non-empty lines should be counted"
    );
}

#[test]
fn review_thread_revision_counts_invalid_utf8_replacement_lines() {
    let workspace_dir =
        std::env::temp_dir().join(format!("soda-review-task-journal-{}", Uuid::new_v4()));
    let session_id = "revision-invalid-utf8";
    let journal_path = task_journal_path(&workspace_dir, session_id);
    fs::create_dir_all(
        journal_path
            .parent()
            .expect("journal path should have a parent"),
    )
    .expect("journal parent directory should be created");
    fs::write(&journal_path, [0xff, b'\n']).expect("journal should be written");

    let result = review_thread_revision(&workspace_dir, session_id).ok();

    fs::remove_dir_all(&workspace_dir).expect("temporary workspace should be removed");
    assert_eq!(
        result,
        Some(1),
        "invalid UTF-8 replacement lines should be counted"
    );
}

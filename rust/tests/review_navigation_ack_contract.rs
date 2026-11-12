use std::fs;
use std::path::{Path, PathBuf};

use soda_rs::review_navigation::{
    acknowledge_review_navigation, ReviewNavigationAckStatus, ReviewNavigationFileError,
};
use uuid::Uuid;

fn temporary_directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "soda-review-navigation-contract-{}",
        Uuid::new_v4()
    ));
    fs::create_dir_all(&path).expect("temporary directory should be created");
    git2::Repository::init(&path).expect("temporary git repository should be created");
    path
}

fn seed_navigation_command(session_dir: &Path, schema_version: u64, command_type: &str) {
    fs::create_dir_all(session_dir.join("runtime")).expect("runtime directory should be created");
    fs::write(
        session_dir.join("runtime").join("command.json"),
        format!(
            "{{\"schemaVersion\":{schema_version},\"type\":\"{command_type}\",\"id\":\"command-invalid\",\"ts\":\"2026-09-28T23:00:00.000Z\",\"status\":\"accepted\",\"target\":{{\"file\":\"src/live.ts\",\"line\":12,\"hunkId\":\"h1\"}}}}\r\n"
        ),
    )
    .expect("navigation command should be written");
    fs::write(
        session_dir.join("journal.ndjson"),
        b"{\"type\":\"review.started\"}\r\n",
    )
    .expect("navigation journal should be written");
}

fn assert_invalid_navigation_fixture(schema_version: u64, command_type: &str, reason: &str) {
    let directory = temporary_directory();
    {
        seed_navigation_command(&directory, schema_version, command_type);
        let command_path = directory.join("runtime").join("command.json");
        let journal_path = directory.join("journal.ndjson");
        let command_before = fs::read(&command_path).expect("command fixture should be readable");
        let journal_before = fs::read(&journal_path).expect("journal fixture should be readable");

        let error = acknowledge_review_navigation(
            &directory,
            "command-invalid",
            ReviewNavigationAckStatus::Applied,
            "2026-09-28T23:01:00.000Z",
            None,
        )
        .expect_err("invalid navigation command should return an error");
        match error {
            ReviewNavigationFileError::InvalidData {
                path,
                reason: actual,
            } => {
                assert_eq!(path, command_path);
                assert_eq!(actual, reason);
            }
            other => panic!("invalid navigation command returned unexpected error: {other:?}"),
        }

        assert_eq!(
            command_before,
            fs::read(&command_path).expect("command should remain readable"),
            "invalid navigation command must not update command file"
        );
        assert_eq!(
            journal_before,
            fs::read(&journal_path).expect("journal should remain readable"),
            "invalid navigation command must not update journal file"
        );
    };
    fs::remove_dir_all(&directory).expect("navigation fixture should be removed");
}

#[test]
fn navigation_acknowledgement_rejects_unsupported_schema_and_type_without_mutation() {
    assert_invalid_navigation_fixture(2, "navigate", "navigation command schemaVersion must be 1");
    assert_invalid_navigation_fixture(1, "refresh", "navigation command type must be navigate");
}

#[test]
fn navigation_acknowledgement_cannot_downgrade_applied_to_failed() {
    let directory = temporary_directory();
    {
        seed_navigation_command(&directory, 1, "navigate");
        acknowledge_review_navigation(
            &directory,
            "command-invalid",
            ReviewNavigationAckStatus::Applied,
            "2026-09-28T23:01:00.000Z",
            None,
        )
        .expect("applied navigation acknowledgement should succeed")
        .expect("matching applied command should return an acknowledgement");

        let command_before = fs::read(directory.join("runtime").join("command.json"))
            .expect("applied command should be readable");
        let journal_before =
            fs::read(directory.join("journal.ndjson")).expect("applied journal should be readable");

        acknowledge_review_navigation(
            &directory,
            "command-invalid",
            ReviewNavigationAckStatus::Failed,
            "2026-09-28T23:02:00.000Z",
            Some("late failure".to_owned()),
        )
        .expect("failed navigation acknowledgement should be checked");

        assert_eq!(
            command_before,
            fs::read(directory.join("runtime").join("command.json"))
                .expect("applied command should remain readable"),
            "applied navigation acknowledgement must not be downgraded"
        );
        assert_eq!(
            journal_before,
            fs::read(directory.join("journal.ndjson"))
                .expect("applied journal should remain readable"),
            "applied navigation acknowledgement must not append a downgrade"
        );
    }
    fs::remove_dir_all(&directory).expect("navigation fixture should be removed");
}

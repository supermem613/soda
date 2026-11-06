use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use soda_rs::review_live_watch::{
    classify_native_live_watch_path, watch_review_path, NativeLiveWatchContext,
    NativeLiveWatchKind, ReviewLiveMode, ReviewLiveSession, ReviewLiveSnapshot, ReviewLiveState,
    ReviewWatchDebouncer, ReviewWatchEvent, ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use soda_rs::review_navigation::{
    acknowledge_review_navigation, ReviewNavigationAckStatus, ReviewNavigationTarget,
};
use uuid::Uuid;

#[test]
fn native_note_journal_keeps_source_navigation_ready() {
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!(
                    "owned watch fixture cleanup failed: {}: {error}",
                    self.0.display()
                );
            }
        }
    }
    let repo = temporary_directory();
    let _cleanup = Cleanup(repo.clone());
    let git = repo.join(".git");
    let worktree = repo.join(".sd").join("worktrees").join("main");
    fs::create_dir_all(git.join("logs").join("refs")).expect("Git log metadata");
    fs::create_dir_all(&worktree).expect("worktree metadata directory");
    let context = NativeLiveWatchContext {
        repo_root: &repo,
        git_dir: Some(&git),
        common_git_dir: None,
        command_path: None,
    };
    for path in [
        repo.join(".sd").join("journal"),
        repo.join(".sd").join("journal").join("0000000001.ndjson"),
    ] {
        assert_eq!(
            classify_native_live_watch_path(&path, &context),
            NativeLiveWatchKind::Ignore
        );
    }
    assert_eq!(
        classify_native_live_watch_path(
            &repo
                .join(".sd")
                .join("worktrees")
                .join("main")
                .join("pending.json"),
            &context,
        ),
        NativeLiveWatchKind::Refresh
    );
    assert_eq!(
        vec![
            classify_native_live_watch_path(&git.join("logs").join("refs"), &context),
            classify_native_live_watch_path(&worktree, &context),
            classify_native_live_watch_path(&git.join("HEAD"), &context),
            classify_native_live_watch_path(&git.join("refs").join("heads").join("main"), &context),
        ],
        vec![
            NativeLiveWatchKind::Ignore,
            NativeLiveWatchKind::Ignore,
            NativeLiveWatchKind::Refresh,
            NativeLiveWatchKind::Refresh
        ],
    );
    fs::remove_dir_all(&worktree).expect("remove owned metadata container");
    assert_eq!(
        classify_native_live_watch_path(&worktree, &context),
        NativeLiveWatchKind::Refresh
    );
}

fn temporary_directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("soda-review-live-watch-{}", Uuid::new_v4()));
    fs::create_dir_all(&path).expect("temporary directory should be created");
    path
}

fn seed_navigation_command(session_dir: &Path, command_id: &str) {
    fs::create_dir_all(session_dir.join("runtime")).expect("runtime directory should be created");
    fs::write(session_dir.join("journal.ndjson"), b"")
        .expect("navigation journal should be created");
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": command_id,
            "ts": "2026-09-28T23:00:00.000Z",
            "status": "accepted",
            "target": {
                "file": "src/live.ts",
                "line": 12,
                "hunkId": "h1"
            }
        }))
        .expect("navigation command should serialize"),
    )
    .expect("navigation command should be written");
}

#[test]
fn worktree_file_named_command_json_is_source_refresh() {
    let repo = PathBuf::from(r"C:\soda-native-live-classify");
    let git = repo.join(".git");
    let context = NativeLiveWatchContext {
        repo_root: &repo,
        git_dir: Some(&git),
        common_git_dir: Some(&git),
        command_path: None,
    };
    assert_eq!(
        classify_native_live_watch_path(&repo.join("command.json"), &context),
        NativeLiveWatchKind::Refresh,
        "a worktree source named command.json is SourceRefresh, not session Navigate"
    );
}

#[test]
fn other_review_session_command_json_is_ignored() {
    let repo = PathBuf::from(r"C:\soda-native-live-classify");
    let git = repo.join(".git");
    let context = NativeLiveWatchContext {
        repo_root: &repo,
        git_dir: Some(&git),
        common_git_dir: Some(&git),
        command_path: None,
    };
    let other = repo
        .join(".sd")
        .join("review")
        .join("sessions")
        .join("other")
        .join("runtime")
        .join("command.json");
    assert_eq!(
        classify_native_live_watch_path(&other, &context),
        NativeLiveWatchKind::Ignore,
        "another session runtime command.json is review-journal Ignore, not Navigate"
    );
}

#[test]
fn this_session_runtime_command_json_is_navigate() {
    let repo = PathBuf::from(r"C:\soda-native-live-classify");
    let git = repo.join(".git");
    let command = repo
        .join(".sd")
        .join("review")
        .join("sessions")
        .join("this")
        .join("runtime")
        .join("command.json");
    let context = NativeLiveWatchContext {
        repo_root: &repo,
        git_dir: Some(&git),
        common_git_dir: Some(&git),
        command_path: Some(&command),
    };
    assert_eq!(
        classify_native_live_watch_path(&command, &context),
        NativeLiveWatchKind::Navigate,
        "this session runtime/command.json is the Navigate identity"
    );
    assert_eq!(
        classify_native_live_watch_path(&repo.join("command.json"), &context),
        NativeLiveWatchKind::Refresh,
        "worktree command.json stays SourceRefresh when the session command path is set"
    );
}

#[test]
fn live_session_subscribers_receive_exact_initial_snapshot() {
    let mut session = ReviewLiveSession::new();
    let expected = ReviewLiveSnapshot {
        mode: ReviewLiveMode::Off,
        state: ReviewLiveState::Idle,
        generation: 0,
        last_success_at: None,
        error: None,
    };
    assert_eq!(session.snapshot(), expected);
    let subscriber = session.subscribe();
    assert_eq!(
        subscriber
            .try_recv()
            .expect("subscriber should synchronously receive initial snapshot"),
        expected
    );
}

#[test]
fn live_session_refresh_start_keeps_generation_until_success() {
    let mut session = ReviewLiveSession::new();
    let subscriber = session.subscribe();
    subscriber
        .try_recv()
        .expect("subscriber should receive initial snapshot");
    session.set_enabled(true);
    subscriber
        .try_recv()
        .expect("subscriber should receive enabled snapshot");

    session.begin_refresh();
    let refreshing = subscriber
        .try_recv()
        .expect("subscriber should synchronously receive refreshing snapshot");
    assert_eq!(
        refreshing.generation, 0,
        "refresh start must not advance generation"
    );

    let at = 1_790_637_660_000_u64;
    session.end_refresh_ok(at);
    let succeeded = subscriber
        .try_recv()
        .expect("subscriber should receive successful refresh");
    assert_eq!(succeeded.generation, 1);
    assert_eq!(succeeded.last_success_at, Some(at));

    session.begin_refresh();
    subscriber
        .try_recv()
        .expect("subscriber should receive second refresh");
    session.end_refresh_error("network down");
    let failed = subscriber
        .try_recv()
        .expect("subscriber should receive failed refresh");
    assert_eq!(failed.generation, 1);
    assert_eq!(failed.state, ReviewLiveState::Error);
    assert_eq!(failed.error.as_deref(), Some("network down"));

    session.mark_stale("unlock edits before refresh");
    let stale = subscriber
        .try_recv()
        .expect("subscriber should receive stale state");
    assert_eq!(stale.state, ReviewLiveState::Stale);
    assert_eq!(stale.error.as_deref(), Some("unlock edits before refresh"));
}

#[test]
fn live_session_disable_returns_to_idle_and_clears_error() {
    let mut session = ReviewLiveSession::new();
    session.set_enabled(true);
    session.begin_refresh();
    session.end_refresh_error("boom");
    session.set_enabled(false);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.mode, ReviewLiveMode::Off);
    assert_eq!(snapshot.state, ReviewLiveState::Idle);
    assert_eq!(snapshot.error, None);
}

#[test]
fn review_watch_debouncer_waits_for_measured_quiet_window_and_merges_events() {
    let observed_at = Instant::now();
    let second_observed_at = observed_at + Duration::from_millis(100);
    let mut debouncer = ReviewWatchDebouncer::new();
    debouncer.push(
        ReviewWatchEvent {
            paths: vec![PathBuf::from("src/first.ts")],
        },
        observed_at,
    );
    debouncer.push(
        ReviewWatchEvent {
            paths: vec![PathBuf::from("src/second.ts")],
        },
        second_observed_at,
    );

    assert!(
        debouncer
            .take_ready(observed_at + Duration::from_millis(249))
            .is_none(),
        "debouncer must wait for 150 ms after the last event"
    );
    let merged = debouncer
        .take_ready(observed_at + Duration::from_millis(250))
        .expect("debouncer should emit at the measured quiet-window boundary");
    assert_eq!(
        merged.paths,
        vec![
            PathBuf::from("src/first.ts"),
            PathBuf::from("src/second.ts")
        ]
    );
}

#[test]
fn filesystem_watch_delivers_file_change_after_debounce_and_close_is_idempotent() {
    let directory = temporary_directory();
    let file = directory.join("review.txt");
    {
        fs::write(&file, "before").expect("watch fixture should be written");
        let mut handle = watch_review_path(&directory).expect("review path should be watched");
        fs::write(&file, "after").expect("watched file should be changed");

        let deadline = Instant::now() + REVIEW_WATCH_DEBOUNCE + Duration::from_secs(5);
        let mut delivered = false;
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match handle.recv_timeout(remaining) {
                Ok(event) => {
                    if event.paths.iter().any(|path| path == &file) {
                        delivered = true;
                        break;
                    }
                }
                Err(ReviewWatchReceiveError::Timeout) => break,
                Err(ReviewWatchReceiveError::Notify(error)) => {
                    panic!("filesystem watcher should not fail: {error}")
                }
                Err(ReviewWatchReceiveError::Closed) => {
                    panic!("filesystem watcher should remain open")
                }
            }
        }
        assert!(
            delivered,
            "file change should arrive before the receiver deadline"
        );
        handle.close().expect("first close should succeed");
        handle.close().expect("second close should be idempotent");
    };
    fs::remove_dir_all(&directory).expect("temporary directory should be removed");
}

#[test]
fn continuous_ready_watch_poll_drains_raw_file_events_after_the_existing_quiet_window() {
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let directory = temporary_directory();
    let _cleanup = Cleanup(directory.clone());
    let file = directory.join("review.txt");
    fs::write(&file, "before").expect("watch fixture should be written");
    let mut handle = watch_review_path(&directory).expect("review path should be watched");
    fs::write(&file, "after").expect("watched file should be changed");

    let deadline = Instant::now() + REVIEW_WATCH_DEBOUNCE + Duration::from_secs(5);
    let mut delivered = false;
    while Instant::now() < deadline {
        match handle.poll_ready() {
            Ok(Some(event)) if event.paths.iter().any(|path| path == &file) => {
                delivered = true;
                break;
            }
            Ok(Some(_)) | Ok(None) => std::hint::spin_loop(),
            Err(ReviewWatchReceiveError::Timeout) => {
                panic!("nonblocking watch poll must not report a timeout")
            }
            Err(ReviewWatchReceiveError::Notify(error)) => {
                panic!("filesystem watcher should not fail: {error}")
            }
            Err(ReviewWatchReceiveError::Closed) => {
                panic!("filesystem watcher should remain open")
            }
        }
    }
    assert!(
        delivered,
        "ready watch polling should drain and deliver the debounced raw file event"
    );
    handle.close().expect("watch handle should close");
}

#[test]
fn navigation_acknowledgements_record_file_backed_applied_and_failed_results() {
    let directory = temporary_directory();
    {
        seed_navigation_command(&directory, "command-applied");
        let applied = acknowledge_review_navigation(
            &directory,
            "command-applied",
            ReviewNavigationAckStatus::Applied,
            "2026-09-28T23:01:00.000Z",
            None,
        )
        .expect("applied navigation acknowledgement should succeed")
        .expect("matching command should return an acknowledgement");
        assert_eq!(applied.command_id, "command-applied");
        assert_eq!(applied.status, ReviewNavigationAckStatus::Applied);
        assert_eq!(applied.timestamp, "2026-09-28T23:01:00.000Z");
        assert_eq!(
            applied.target,
            ReviewNavigationTarget {
                file: "src/live.ts".to_owned(),
                line: Some(12),
                hunk_id: Some("h1".to_owned()),
            }
        );
        assert_eq!(applied.error, None);

        let command: Value = serde_json::from_str(
            &fs::read_to_string(directory.join("runtime").join("command.json"))
                .expect("updated command should be readable"),
        )
        .expect("updated command should be valid JSON");
        assert_eq!(command["id"], "command-applied");
        assert_eq!(command["status"], "applied");
        assert_eq!(command["ts"], "2026-09-28T23:01:00.000Z");
        assert_eq!(command["target"]["file"], "src/live.ts");
        let applied_event: Value = serde_json::from_str(
            fs::read_to_string(directory.join("journal.ndjson"))
                .expect("applied journal should be readable")
                .lines()
                .next()
                .expect("applied journal should contain an event"),
        )
        .expect("applied journal event should be valid JSON");
        assert_eq!(applied_event["type"], "nav.applied");
        assert_eq!(applied_event["commandId"], "command-applied");
        assert_eq!(applied_event["ts"], "2026-09-28T23:01:00.000Z");
        assert_eq!(applied_event["target"]["file"], "src/live.ts");
        assert_eq!(applied_event["target"]["line"], 12);
        assert_eq!(applied_event["target"]["hunkId"], "h1");
        assert!(
            applied_event.get("error").is_none(),
            "applied journal event must omit error when none"
        );

        fs::remove_dir_all(&directory).expect("applied fixture should be removed");
        let failed_directory = temporary_directory();
        seed_navigation_command(&failed_directory, "command-failed");
        let failed = acknowledge_review_navigation(
            &failed_directory,
            "command-failed",
            ReviewNavigationAckStatus::Failed,
            "2026-09-28T23:02:00.000Z",
            Some("file was not found".to_owned()),
        )
        .expect("failed navigation acknowledgement should succeed")
        .expect("matching failed command should return an acknowledgement");
        assert_eq!(failed.command_id, "command-failed");
        assert_eq!(failed.status, ReviewNavigationAckStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("file was not found"));
        let failed_command: Value = serde_json::from_str(
            &fs::read_to_string(failed_directory.join("runtime").join("command.json"))
                .expect("failed command should be readable"),
        )
        .expect("failed command should be valid JSON");
        assert_eq!(failed_command["status"], "failed");
        assert_eq!(failed_command["error"], "file was not found");
        let failed_event: Value = serde_json::from_str(
            fs::read_to_string(failed_directory.join("journal.ndjson"))
                .expect("failed journal should be readable")
                .lines()
                .next()
                .expect("failed journal should contain an event"),
        )
        .expect("failed journal event should be valid JSON");
        assert_eq!(failed_event["type"], "nav.failed");
        assert_eq!(failed_event["commandId"], "command-failed");
        assert_eq!(failed_event["ts"], "2026-09-28T23:02:00.000Z");
        assert_eq!(failed_event["target"]["file"], "src/live.ts");
        assert_eq!(failed_event["target"]["line"], 12);
        assert_eq!(failed_event["target"]["hunkId"], "h1");
        assert_eq!(failed_event["error"], "file was not found");
        fs::remove_dir_all(&failed_directory).expect("failed fixture should be removed");
    };
    if directory.exists() {
        fs::remove_dir_all(&directory).expect("navigation fixture should be removed");
    }
}

#[test]
fn navigation_acknowledgement_requires_matching_command_id() {
    let directory = temporary_directory();
    {
        seed_navigation_command(&directory, "command-current");
        let command_path = directory.join("runtime").join("command.json");
        let journal_path = directory.join("journal.ndjson");
        let command_before = fs::read(&command_path).expect("command fixture should be readable");
        let journal_before = fs::read(&journal_path).expect("journal fixture should be readable");

        let _acknowledgement = acknowledge_review_navigation(
            &directory,
            "command-stale",
            ReviewNavigationAckStatus::Applied,
            "2026-09-28T23:03:00.000Z",
            None,
        )
        .expect("stale navigation acknowledgement should be checked");

        assert_eq!(
            command_before,
            fs::read(&command_path).expect("command should remain readable"),
            "stale navigation command ID must not update command file"
        );
        assert_eq!(
            journal_before,
            fs::read(&journal_path).expect("journal should remain readable"),
            "stale navigation command ID must not update journal file"
        );
        assert!(
            _acknowledgement.is_none(),
            "stale navigation command ID must be rejected"
        );
    };
    fs::remove_dir_all(&directory).expect("stale navigation fixture should be removed");
}

#[test]
fn navigation_acknowledgement_missing_command_is_a_noop() {
    let directory = temporary_directory();
    {
        let acknowledgement = acknowledge_review_navigation(
            &directory,
            "command-missing",
            ReviewNavigationAckStatus::Applied,
            "2026-09-28T23:04:00.000Z",
            None,
        )
        .expect("missing navigation command should be a no-op");
        assert!(
            acknowledgement.is_none(),
            "missing navigation command should return no acknowledgement"
        );
    };
    fs::remove_dir_all(&directory).expect("missing command fixture should be removed");
}

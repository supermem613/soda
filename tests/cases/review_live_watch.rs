use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use soda_rs::review_live_watch::{
    watch_review_path, ReviewLiveMode, ReviewLiveSession, ReviewLiveSnapshot, ReviewLiveState,
    ReviewWatchDebouncer, ReviewWatchEvent, ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use uuid::Uuid;

fn temporary_directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("soda-review-live-watch-{}", Uuid::new_v4()));
    fs::create_dir_all(&path).expect("temporary directory should be created");
    git2::Repository::init(&path).expect("temporary git repository should be created");
    path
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
                Err(ReviewWatchReceiveError::DebouncerPoisoned) => {
                    panic!("filesystem watcher debouncer should remain usable")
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

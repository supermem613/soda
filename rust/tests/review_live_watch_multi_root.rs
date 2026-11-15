use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use soda_rs::review_live_watch::{
    watch_review_paths, ReviewWatchReceiveError, REVIEW_WATCH_DEBOUNCE,
};
use uuid::Uuid;

fn temporary_directory() -> PathBuf {
    let path =
        std::env::temp_dir().join(format!("soda-review-live-watch-multi-{}", Uuid::new_v4()));
    fs::create_dir_all(&path).expect("temporary directory should be created");
    path
}

#[test]
fn multi_root_watch_reports_invalid_root_and_coalesces_valid_roots_after_debounce() {
    let directory = temporary_directory();
    {
        let first_root = directory.join("first");
        let second_root = directory.join("second");
        let invalid_root = directory.join("missing");
        fs::create_dir_all(&first_root).expect("first root should be created");
        fs::create_dir_all(&second_root).expect("second root should be created");

        let first_file = first_root.join("first.txt");
        let second_file = second_root.join("second.txt");
        fs::write(&first_file, "before").expect("first watch fixture should be written");
        fs::write(&second_file, "before").expect("second watch fixture should be written");

        let mut handle = watch_review_paths([
            first_root.clone(),
            invalid_root.clone(),
            second_root.clone(),
        ])
        .expect("valid roots should keep the multi-root watcher active");

        assert_eq!(handle.setup_errors().len(), 1);
        assert_eq!(handle.setup_errors()[0].root, invalid_root);

        let changed_at = Instant::now();
        fs::write(&first_file, "after").expect("first watched file should be changed");
        fs::write(&second_file, "after").expect("second watched file should be changed");

        let deadline = changed_at + Duration::from_secs(5);
        let mut event_count = 0;
        let mut delivered_paths = Vec::new();
        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match handle.recv_timeout(remaining) {
                Ok(event) => {
                    event_count += 1;
                    delivered_paths.extend(event.paths);
                    if delivered_paths.iter().any(|path| path == &first_file)
                        && delivered_paths.iter().any(|path| path == &second_file)
                    {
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
            delivered_paths.iter().any(|path| path == &first_file),
            "first valid root should deliver its file change"
        );
        assert!(
            delivered_paths.iter().any(|path| path == &second_file),
            "second valid root should deliver its file change"
        );
        assert_eq!(
            event_count, 1,
            "native changes from both valid roots should be coalesced into one event"
        );
        assert!(
            delivered_paths
                .iter()
                .all(|path| !path.starts_with(&invalid_root)),
            "invalid roots must not deliver filesystem events"
        );
        assert!(
            changed_at.elapsed() >= REVIEW_WATCH_DEBOUNCE,
            "coalesced delivery must wait for the measured quiet window"
        );

        handle.close().expect("multi-root watcher should close");
    };
    fs::remove_dir_all(&directory).expect("temporary directory should be removed");
}

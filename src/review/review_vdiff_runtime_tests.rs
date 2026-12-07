#[cfg(all(test, windows))]
mod tests {
    use super::super::{
        load_vdiff_window_placement_from_path, native_source_adopt,
        publish_native_ready_then_discover_history, save_vdiff_window_placement_to_path,
        spawn_native_source_runtime, write_native_ready,
    };
    use crate::review_native_session::NativeReviewSession;
    use crate::sidecar::OpenedFile;
    use crate::test_support::Required;
    use crate::workspace_paths::WorkspacePaths;
    use crate::workspace_store::WorkspaceStore;
    use git2::{Repository, Signature};
    use soda_windows::SourceLiveCommand;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
        Arc, Barrier, Mutex,
    };
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    const REFRESHED_BODY: &str = "WATCHER-REFRESHED-BODY-ORACLE-7A31";
    // The full watcher-to-presentation test took 0.72 s; keep the existing 10 s STA margin.
    const NATIVE_TEST_TIMEOUT: Duration = Duration::from_secs(10);

    #[test]
    fn native_ready_triggers_history_discovery_after_publication() {
        let published = Arc::new(AtomicBool::new(false));
        let ready = published.clone();
        let (discover, requests) = mpsc::channel();

        publish_native_ready_then_discover_history(
            || {
                ready.store(true, Ordering::Release);
                Ok(())
            },
            &discover,
        )
        .required("publish native readiness");

        assert!(
            published.load(Ordering::Acquire),
            "history discovery must be requested from the ready callback"
        );
        assert!(matches!(
            requests.try_recv(),
            Ok(SourceLiveCommand::RefreshHistory)
        ));
    }

    #[test]
    fn native_ready_replacement_never_exposes_partial_json() {
        let root = std::env::temp_dir().join(format!("soda-native-ready-race-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).required("create ready race directory");
        let ready_path = root.join("ready.json");
        write_native_ready(&ready_path, Some("initial"), 1, "live")
            .required("write initial ready file");

        let start = Arc::new(Barrier::new(2));
        let finished = Arc::new(AtomicBool::new(false));
        let reader_path = ready_path.clone();
        let reader_start = start.clone();
        let reader_finished = finished.clone();
        let reader = thread::spawn(move || {
            reader_start.wait();
            let mut invalid = None;
            while !reader_finished.load(Ordering::Acquire) {
                let bytes = fs::read(&reader_path).required("read ready file during replacement");
                if let Err(error) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    invalid = Some(format!("{error}; bytes={}", bytes.len()));
                    break;
                }
                thread::yield_now();
            }
            invalid
        });

        start.wait();
        let large_session_id = "replacement".repeat(1_000_000);
        write_native_ready(&ready_path, Some(&large_session_id), 2, "live")
            .required("replace ready file");
        finished.store(true, Ordering::Release);
        let invalid = reader.join().required("ready observer did not panic");
        fs::remove_dir_all(&root).required("remove ready race directory");

        assert!(
            invalid.is_none(),
            "ready path exposed partial JSON during replacement: {}",
            invalid.unwrap_or_default()
        );
    }

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn live_repo() -> Fixture {
        let root =
            std::env::temp_dir().join(format!("soda-native-refresh-chain-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).required("create live fixture");
        let repository = Repository::init(&root).required("initialize git repository");
        let mut index = repository.index().required("read index");
        for path in ["tracked.txt", "unselected.txt", "new-file.txt"] {
            fs::write(root.join(path), "before\n").required("write committed content");
            index.add_path(Path::new(path)).required("add fixture");
        }
        index.write().required("persist index");
        let tree = repository
            .find_tree(index.write_tree().required("write tree"))
            .required("read tree");
        let signature =
            Signature::now("Review Test", "review@example.invalid").required("create signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
            .required("commit fixture");
        let have_rev = tree
            .get_path(Path::new("tracked.txt"))
            .required("read fixture blob")
            .id()
            .to_string();
        crate::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
            .required("initialize soda workspace");
        fs::write(root.join("tracked.txt"), "initial worktree body\n")
            .required("write worktree change");
        let status =
            crate::status::run(&["--summary".to_owned()], &root).required("read fixture worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .required("fixture worktree name");
        WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree)
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: "tracked.txt".to_owned(),
                    depot_path: "//depot/tracked.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "2026-01-01T00:00:00.000Z",
            )
            .required("open pending working-set file");
        Fixture(root)
    }

    fn event_number(event: &str, field: &str) -> Option<u64> {
        event
            .split_whitespace()
            .find_map(|part| part.strip_prefix(&format!("{field}="))?.parse().ok())
    }

    fn wait_for_event(
        receiver: &Receiver<String>,
        description: &str,
        mut matches: impl FnMut(&str) -> bool,
    ) -> Result<String, String> {
        let deadline = Instant::now() + NATIVE_TEST_TIMEOUT;
        let mut recent = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match receiver.recv_timeout(remaining) {
                Ok(event) if matches(&event) => return Ok(event),
                Ok(event) => recent.push(event),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(format!(
                        "diagnostic channel closed before {description}; recent={recent:?}"
                    ));
                }
            }
        }
        Err(format!(
            "timed out waiting for {description}; recent={recent:?}"
        ))
    }

    struct RunningViewer {
        pid: u32,
        done: Receiver<Result<(), String>>,
        thread: Option<JoinHandle<()>>,
        ended: bool,
    }

    impl RunningViewer {
        fn close_and_join(&mut self) -> Result<(), String> {
            soda_native_test_support::close_review_frame(self.pid)
                .map_err(|error| error.to_string())?;
            let result = self
                .done
                .recv_timeout(NATIVE_TEST_TIMEOUT)
                .map_err(|error| format!("native viewer did not stop after WM_CLOSE: {error}"))?;
            self.thread
                .take()
                .required("native viewer thread is present")
                .join()
                .map_err(|_| "native viewer thread panicked".to_owned())?;
            self.ended = true;
            result
        }
    }

    impl Drop for RunningViewer {
        fn drop(&mut self) {
            if self.ended {
                return;
            }
            let _ = soda_native_test_support::close_review_frame(self.pid);
            if let Ok(Ok(())) = self.done.recv_timeout(NATIVE_TEST_TIMEOUT) {}
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
            self.ended = true;
        }
    }

    fn start_viewer(
        session: NativeReviewSession,
        initial: soda_windows::SourceViewerAdopt,
        diagnostics: mpsc::Sender<String>,
        ready: mpsc::Sender<()>,
        done: mpsc::Sender<Result<(), String>>,
    ) -> Result<JoinHandle<()>, String> {
        let generation = initial.adopt.generation;
        let files = initial.adopt.files.clone();
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::from([initial])));
        let (commands, worker) = spawn_native_source_runtime(session, pending.clone())?;
        let initial_adopt = pending
            .lock()
            .required("native source adopt queue")
            .front()
            .cloned()
            .required("initial native source adopt");
        let runtime = soda_windows::SourceRuntime {
            generation,
            commands: commands.clone(),
            pending,
            active_file_identity: initial_adopt.adopt.active_file_identity.clone(),
            file_identities: initial_adopt.adopt.file_identities.clone(),
            sources: initial_adopt.sources.clone(),
            source_identity: initial_adopt.source_identity.clone(),
            bound_oid: initial_adopt.bound_oid.clone(),
            binding_revision: initial_adopt.binding_revision,
            inventory_revision: initial_adopt.inventory_revision,
        };
        let viewer = thread::Builder::new()
            .name("soda-native-refresh-chain-ui".to_owned())
            .spawn(move || {
                let result = soda_windows::run_live_sources_supervised(
                    files,
                    generation,
                    move || ready.send(()).map_err(|error| error.to_string()),
                    move |event| {
                        diagnostics
                            .send(event.to_owned())
                            .map_err(|error| error.to_string())
                    },
                    runtime,
                    &worker,
                );
                let _ = commands.send(soda_windows::SourceLiveCommand::Shutdown);
                let worker_result = worker
                    .join()
                    .map_err(|_| "native source runtime panicked".to_owned())
                    .and_then(|result| result);
                let result = match (result, worker_result) {
                    (Ok(()), Ok(())) => Ok(()),
                    (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                    (Err(ui), Err(worker)) => Err(format!("{ui}; runtime: {worker}")),
                };
                let _ = done.send(result);
            })
            .map_err(|error| format!("cannot spawn native viewer STA: {error}"))?;
        Ok(viewer)
    }

    #[test]
    fn selected_file_is_ready_before_unrelated_bodies_are_available() {
        let fixture = live_repo();
        let repository = Repository::open(&fixture.0).required("open fixture");
        let have_rev = repository
            .head()
            .required("fixture HEAD")
            .peel_to_tree()
            .required("fixture tree")
            .get_path(Path::new("new-file.txt"))
            .required("healthy second file")
            .id();
        let status =
            crate::status::run(&["--summary".to_owned()], &fixture.0).required("read worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .required("worktree name");
        let store = WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree);
        for (path, revision) in [
            ("unselected.txt", git2::Oid::ZERO_SHA1),
            ("new-file.txt", have_rev),
        ] {
            store
                .open_file(
                    "default",
                    OpenedFile {
                        workspace_path: path.to_owned(),
                        depot_path: format!("//depot/{path}"),
                        action: "edit".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: revision.to_string(),
                        opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "2026-01-01T00:00:00.000Z",
                )
                .required("advertise pending file");
        }
        fs::write(fixture.0.join("new-file.txt"), "healthy second body\n")
            .required("write healthy second file");
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &[]).required("open source inventory");
        session.select_file("tracked.txt", Some("default"));

        let first = native_source_adopt(&mut session).required(
            "selected content must be ready even if an unrelated base blob is unavailable",
        );
        assert_eq!(
            first.adopt.files[first.adopt.selected].new.text(),
            "initial worktree body\n"
        );
        assert_eq!(
            first.adopt.file_identities,
            [
                ("new-file.txt".to_owned(), "default".to_owned()),
                ("tracked.txt".to_owned(), "default".to_owned()),
                ("unselected.txt".to_owned(), "default".to_owned()),
            ]
        );

        session.select_file("new-file.txt", Some("default"));
        let second = native_source_adopt(&mut session).required("load the newly selected file");
        assert_eq!(
            second.adopt.files[second.adopt.selected].new.text(),
            "healthy second body\n"
        );
        session.close().required("close source inventory");
    }

    #[test]
    fn offline_inline_comments_do_not_create_session_or_writer_lock_files() {
        let fixture = live_repo();
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open offline live review session");
        let adopt = native_source_adopt(&mut session).required("load initial source adopt");
        let selected = &adopt.adopt.files[adopt.adopt.selected];
        let (git_dir, common_git_dir) = session.git_dirs().required("read Git directories");

        let posted = session
            .review_context(
                selected.old.text(),
                selected.new.text(),
                soda_ui_contract::NativeContextAction::PostNote {
                    line: Some(1),
                    body: "verify offline comment export".to_owned(),
                },
            )
            .required("post offline inline note");
        assert_eq!(posted.inline_threads.len(), 1);
        assert_eq!(posted.open_note_count, 1);

        let exported = session
            .review_context(
                selected.old.text(),
                selected.new.text(),
                soda_ui_contract::NativeContextAction::CopyAllNotes,
            )
            .required("export offline inline notes");
        let markdown = exported
            .clipboard_text
            .as_deref()
            .required("clipboard markdown");
        assert!(markdown.contains("verify offline comment export"));
        assert!(markdown.contains(selected.path.as_str()));
        assert_eq!(exported.open_note_count, 1);
        assert!(
            !fixture.0.join(".sd").join("review").exists(),
            "offline review must not create .sd/review"
        );
        assert!(
            !git_dir.join("soda-review-writer-locks").exists()
                && !common_git_dir.join("soda-review-writer-locks").exists(),
            "offline review must not create soda-review-writer-locks"
        );
    }

    #[test]
    fn nested_selected_file_watch_paths_compare_components() {
        let fixture = live_repo();
        fs::create_dir_all(fixture.0.join("src")).required("create nested source directory");
        fs::write(fixture.0.join("src").join("nested.txt"), "nested live\n")
            .required("write nested selected file");
        let repository = Repository::open(&fixture.0).required("open nested fixture repository");
        let have_rev = repository
            .blob(b"nested base\n")
            .required("create nested base blob")
            .to_string();
        let status = crate::status::run(&["--summary".to_owned()], &fixture.0)
            .required("read nested worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .required("nested worktree name");
        WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree)
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: "src/nested.txt".to_owned(),
                    depot_path: "//depot/src/nested.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    auto: None,
                    moved_from: None,
                },
                "2026-01-01T00:00:00.000Z",
            )
            .required("open nested selected file");

        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open nested live session");
        session.refresh().required("refresh nested live session");
        assert!(session.select_file("src/nested.txt", Some("default")));

        let slash_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![fixture.0.join("src").join("nested.txt")],
        };
        assert!(super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &slash_event,
        ));

        let backslash_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![PathBuf::from(format!(
                r"{}\src\nested.txt",
                fixture.0.display()
            ))],
        };
        assert!(super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &backslash_event,
        ));
    }

    #[test]
    fn git_and_selected_file_watch_events_are_refresh_eligible() {
        let fixture = live_repo();
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open live source runtime session");
        native_source_adopt(&mut session).required("load initial source adopt");
        let (git_dir, common_git_dir) = session.git_dirs().required("read Git directories");
        let selected = session
            .snapshot()
            .selected
            .as_ref()
            .map(|(path, _)| path.clone())
            .unwrap_or_else(|| "tracked.txt".to_owned());

        let selected_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![fixture.0.join(&selected)],
        };
        assert!(super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &selected_event,
        ));

        let unselected_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![fixture.0.join("unselected.txt")],
        };
        assert!(!super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &unselected_event,
        ));

        for git_dir in [git_dir, common_git_dir] {
            let ref_event = crate::review_live_watch::ReviewWatchEvent {
                paths: vec![git_dir.join("refs").join("heads").join("topic")],
            };
            assert!(super::super::live_watch_refresh_required(
                &session, &fixture.0, &ref_event,
            ));
        }

        let pending_path = session.pending_path().required("worktree pending path");
        let pending_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![pending_path.clone()],
        };
        assert!(super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &pending_event,
        ));
        let temp_pending_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![PathBuf::from(format!(
                "{}.tmp.123.0",
                pending_path.display()
            ))],
        };
        assert!(super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &temp_pending_event,
        ));
        let other_worktree_event = crate::review_live_watch::ReviewWatchEvent {
            paths: vec![fixture
                .0
                .join(".sd")
                .join("worktrees")
                .join("other-worktree")
                .join("pending.json")],
        };
        assert!(!super::super::live_watch_refresh_required(
            &session,
            &fixture.0,
            &other_worktree_event,
        ));
    }

    #[test]
    fn unchanged_history_refresh_preserves_generation_and_inventory() {
        let fixture = live_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
            .required("open live history session");
        let _ = session
            .refresh_history_catalogue()
            .required("load history catalogue");
        let oid = session
            .snapshot()
            .sources
            .first()
            .map(|source| source.id.clone())
            .required("at least one advertised history commit");
        session
            .select_history_source(&oid)
            .required("select advertised history commit");
        let before = session.snapshot();
        let after = session
            .refresh()
            .required("refresh unchanged history commit");
        assert_eq!(
            after.generation, before.generation,
            "unchanged history refresh must not bump generation"
        );
        assert_eq!(
            after.inventory_revision, before.inventory_revision,
            "unchanged history refresh must not bump inventory_revision"
        );
    }

    #[test]
    fn source_runtime_does_not_publish_periodic_adopts() {
        let fixture = live_repo();
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open live source runtime session");
        native_source_adopt(&mut session).required("load initial source adopt");

        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (commands, worker) =
            spawn_native_source_runtime(session, pending.clone()).required("start source runtime");
        let deadline = Instant::now() + Duration::from_millis(450);
        loop {
            assert!(
                pending.lock().required("native adopt queue").is_empty(),
                "source runtime must not publish adopts without an explicit refresh or file-change event"
            );
            if Instant::now() >= deadline {
                break;
            }
            thread::yield_now();
        }

        commands
            .send(soda_windows::SourceLiveCommand::Shutdown)
            .required("stop source runtime");
        worker
            .join()
            .required("join source runtime")
            .required("source runtime succeeds");
    }

    #[test]
    fn watcher_does_not_adopt_when_an_unselected_file_changes() {
        let fixture = live_repo();
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open live source runtime session");
        native_source_adopt(&mut session).required("load initial source adopt");

        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (commands, worker) =
            spawn_native_source_runtime(session, pending.clone()).required("start source runtime");
        fs::write(
            fixture.0.join("unselected.txt"),
            "unselected changed live\n",
        )
        .required("edit an unselected live file");

        let deadline = Instant::now() + Duration::from_millis(450);
        loop {
            assert!(
                pending.lock().required("native adopt queue").is_empty(),
                "source runtime must not publish adopts for edits to unselected files"
            );
            if Instant::now() >= deadline {
                break;
            }
            thread::yield_now();
        }

        commands
            .send(soda_windows::SourceLiveCommand::Shutdown)
            .required("stop source runtime");
        worker
            .join()
            .required("join source runtime")
            .required("source runtime succeeds");
    }

    #[test]
    fn explicit_refresh_reloads_the_whole_changelist_and_preserves_selection() {
        let fixture = live_repo();
        let repository = Repository::open(&fixture.0).required("open fixture repository");
        let tree = repository
            .head()
            .required("read fixture HEAD")
            .peel_to_tree()
            .required("read committed fixture tree");
        let status =
            crate::status::run(&["--summary".to_owned()], &fixture.0).required("read worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .required("fixture worktree name");
        let store = WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree);
        let open_file = |path: &str| {
            store
                .open_file(
                    "default",
                    OpenedFile {
                        workspace_path: path.to_owned(),
                        depot_path: format!("//depot/{path}"),
                        action: "edit".to_owned(),
                        file_type: "text".to_owned(),
                        have_rev: tree
                            .get_path(Path::new(path))
                            .required("read committed fixture file")
                            .id()
                            .to_string(),
                        opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                        auto: None,
                        moved_from: None,
                    },
                    "2026-01-01T00:00:00.000Z",
                )
                .required("open changelist file");
        };
        fs::write(fixture.0.join("unselected.txt"), "unselected v1\n")
            .required("write initial unselected content");
        open_file("unselected.txt");
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), "default".to_owned()])
                .required("open live changelist");
        native_source_adopt(&mut session).required("load the initial changelist");

        fs::write(fixture.0.join("unselected.txt"), "unselected v2\n")
            .required("edit the unselected file");
        fs::write(fixture.0.join("new-file.txt"), "new changelist file\n")
            .required("write newly opened file");
        open_file("new-file.txt");

        // Edits precede watcher startup so only the explicit request can reload them.
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (commands, worker) =
            spawn_native_source_runtime(session, pending.clone()).required("start source runtime");
        commands
            .send(soda_windows::SourceLiveCommand::Refresh)
            .required("request toolbar refresh");
        let next_adopt = || {
            let deadline = Instant::now() + NATIVE_TEST_TIMEOUT;
            loop {
                if let Some(adopt) = pending.lock().required("native adopt queue").pop_front() {
                    break adopt;
                }
                assert!(
                    Instant::now() < deadline,
                    "source request must publish content"
                );
                thread::yield_now();
            }
        };
        let mut refreshed = next_adopt();
        assert_eq!(
            refreshed.adopt.active_file_identity,
            Some(("tracked.txt".to_owned(), "default".to_owned()))
        );
        assert_eq!(
            refreshed
                .adopt
                .files
                .get(refreshed.adopt.selected)
                .map(|file| file.path.as_str()),
            Some("tracked.txt")
        );
        let identities = refreshed.adopt.file_identities.clone();
        let mut contents = Vec::new();
        for (index, identity) in identities.into_iter().enumerate() {
            commands
                .send(soda_windows::SourceLiveCommand::Select {
                    index,
                    generation: refreshed.adopt.generation,
                    source_identity: refreshed.source_identity.clone(),
                    file_identity: Some(identity),
                    binding_revision: refreshed.binding_revision,
                    inventory_revision: refreshed.inventory_revision,
                })
                .required("select a refreshed file");
            refreshed = next_adopt();
            let file = &refreshed.adopt.files[refreshed.adopt.selected];
            contents.push((file.path.clone(), file.new.text().to_owned()));
        }
        commands
            .send(soda_windows::SourceLiveCommand::Shutdown)
            .required("stop source runtime");
        worker
            .join()
            .required("join source runtime")
            .required("source runtime succeeds");
        contents.sort_unstable();
        assert_eq!(
            contents
                .iter()
                .map(|(path, body)| (path.as_str(), body.as_str()))
                .collect::<Vec<_>>(),
            [
                ("new-file.txt", "new changelist file\n"),
                ("tracked.txt", "initial worktree body\n"),
                ("unselected.txt", "unselected v2\n"),
            ]
        );
    }

    #[test]
    fn watcher_refresh_reaches_adoption_and_successful_native_presentation() -> Result<(), String> {
        let _desktop = soda_native_test_support::ActiveDesktop::reserve()
            .required("reserve owned in-process native desktop");
        let fixture = live_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &[])
            .required("open live working-set session");
        let initial = native_source_adopt(&mut session).required("create initial source adopt");
        let (diagnostics_tx, diagnostics_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let ui_thread = start_viewer(session, initial, diagnostics_tx, ready_tx, done_tx)?;
        let mut viewer = RunningViewer {
            pid: std::process::id(),
            done: done_rx,
            thread: Some(ui_thread),
            ended: false,
        };
        ready_rx
            .recv_timeout(NATIVE_TEST_TIMEOUT)
            .required("native viewer should finish startup");

        let initial_event = wait_for_event(&diagnostics_rx, "initial native adoption", |event| {
            event.contains("native live-observe: stage=adopt ")
        })
        .required("initial source should be adopted");
        let initial_generation =
            event_number(&initial_event, "generation").required("initial generation");
        let initial_presentation =
            event_number(&initial_event, "presentation").required("initial presentation");

        fs::write(fixture.0.join("tracked.txt"), format!("{REFRESHED_BODY}\n"))
            .required("write refreshed source body");
        let refreshed_adopt = wait_for_event(&diagnostics_rx, "watcher source adoption", |event| {
            event.contains("native live-observe: stage=adopt ")
                && (event_number(event, "generation")
                    .is_some_and(|generation| generation > initial_generation)
                    || event_number(event, "presentation")
                        .is_some_and(|presentation| presentation > initial_presentation))
        })
        .required("filesystem watcher should refresh and adopt the changed source");
        let generation = event_number(&refreshed_adopt, "generation").required("new generation");
        let adopt_presentation =
            event_number(&refreshed_adopt, "presentation").required("new presentation");
        let body_presentation =
            wait_for_event(&diagnostics_rx, "refreshed body replacement", |event| {
                event.contains("native live-observe: stage=replace-presentation ")
                    && event_number(event, "generation") == Some(generation)
                    && event_number(event, "presentation")
                        .is_some_and(|presentation| presentation >= adopt_presentation)
                    && event_number(event, "documentChars").is_some_and(|characters| characters > 0)
            })
            .required("refreshed source body should replace the loading presentation");
        let presentation =
            event_number(&body_presentation, "presentation").required("body presentation");

        let presented = wait_for_event(
            &diagnostics_rx,
            "successful presentation of the refreshed source",
            |event| {
                event.contains("native live-observe: stage=presented ")
                    && event_number(event, "generation") == Some(generation)
                    && event_number(event, "presentation") == Some(presentation)
            },
        )
        .required("refreshed source should reach successful native presentation");
        assert!(
            presented.contains("tracked.txt,default"),
            "successful presentation should name its active file and changelist: {presented}"
        );
        assert!(
            presented.contains("bodyConfirmed=true"),
            "successful presentation should confirm the active body: {presented}"
        );
        assert!(
            event_number(&presented, "documentChars").is_some_and(|characters| characters > 0),
            "successful presentation should report a non-empty native document: {presented}"
        );

        viewer
            .close_and_join()
            .required("native viewer should close and stop its runtime cleanly");
        Ok(())
    }

    #[test]
    fn native_source_adopt_preserves_added_and_deleted_status_for_unselected_files() {
        let fixture = live_repo();
        let repository = Repository::open(&fixture.0).required("open fixture repo");
        fs::write(fixture.0.join("Removed.txt"), "old removed line\n")
            .required("write file to be deleted");
        let mut index = repository.index().required("open fixture index");
        index
            .add_path(Path::new("Removed.txt"))
            .required("stage file to be deleted");
        index.write().required("write index");
        let parent = repository
            .head()
            .required("read head")
            .peel_to_commit()
            .required("peel head commit");
        let tree = repository
            .find_tree(index.write_tree().required("write tree"))
            .required("read tree");
        let signature =
            Signature::now("Review Test", "review@example.invalid").required("create signature");
        repository
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "add removed file",
                &tree,
                &[&parent],
            )
            .required("commit removed file");

        fs::remove_file(fixture.0.join("Removed.txt")).required("delete file from worktree");
        fs::write(fixture.0.join("Added.txt"), "brand new line\n")
            .required("write newly added file");

        let status =
            crate::status::run(&["--summary".to_owned()], &fixture.0).required("read worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .required("fixture worktree name");
        let store = WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree);
        store
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: fixture.0.join("Added.txt").to_string_lossy().into_owned(),
                    depot_path: "//depot/added.txt".to_owned(),
                    action: "add".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "0".to_owned(),
                    opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    auto: Some(true),
                    moved_from: None,
                },
                "2026-01-01T00:00:00.000Z",
            )
            .required("open added file");
        store
            .open_file(
                "default",
                OpenedFile {
                    workspace_path: "Removed.txt".to_owned(),
                    depot_path: "//depot/removed.txt".to_owned(),
                    action: "delete".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev: "head".to_owned(),
                    opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                    auto: Some(true),
                    moved_from: None,
                },
                "2026-01-01T00:00:00.000Z",
            )
            .required("open deleted file");

        let mut session =
            NativeReviewSession::open_live(&fixture.0, &[]).required("open native review session");
        let initial = native_source_adopt(&mut session).required("build initial adopt");

        let added = initial
            .adopt
            .files
            .iter()
            .find(|file| file.path == "Added.txt")
            .required("added file in initial adopt");
        let deleted = initial
            .adopt
            .files
            .iter()
            .find(|file| file.path == "Removed.txt")
            .required("deleted file in initial adopt");
        assert_eq!(
            added.change_status(),
            soda_ui_contract::FileStatus::Added,
            "unselected added file must keep Added status"
        );
        assert_eq!(
            deleted.change_status(),
            soda_ui_contract::FileStatus::Deleted,
            "unselected deleted file must keep Deleted status"
        );

        assert!(session.select_file("Added.txt", Some("default")));
        let added_adopt = native_source_adopt(&mut session).required("adopt selected added file");
        let selected_added = &added_adopt.adopt.files[added_adopt.adopt.selected];
        assert_eq!(selected_added.path, "Added.txt");
        assert_eq!(selected_added.notice, None);
        assert_eq!(selected_added.new.text(), "brand new line\n");
        assert_eq!(
            selected_added.change_status(),
            soda_ui_contract::FileStatus::Added
        );

        assert!(session.select_file("Removed.txt", Some("default")));
        let deleted_adopt =
            native_source_adopt(&mut session).required("adopt selected deleted file");
        let selected_deleted = &deleted_adopt.adopt.files[deleted_adopt.adopt.selected];
        assert_eq!(selected_deleted.path, "Removed.txt");
        assert_eq!(selected_deleted.notice, None);
        assert_eq!(selected_deleted.old.text(), "old removed line\n");
        assert_eq!(
            selected_deleted.change_status(),
            soda_ui_contract::FileStatus::Deleted
        );
    }

    #[test]
    fn watcher_reloads_file_owner_after_external_changelist_assignment() {
        let fixture = live_repo();
        let assign_tracked = crate::render_non_interactive_at(
            &fixture.0,
            ["assign", "-c", "weaponize-p2", "tracked.txt"],
        );
        assert_eq!(
            assign_tracked.exit_code, 0,
            "seed named changelist failed: {}",
            assign_tracked.stdout
        );
        fs::write(
            fixture.0.join("unselected.txt"),
            "unselected modified body\n",
        )
        .required("write default-owned working-tree edit");

        let mut session = NativeReviewSession::open_live(&fixture.0, &[])
            .required("open live working-set review");
        assert!(session.select_file("tracked.txt", Some("weaponize-p2")));
        let initial = native_source_adopt(&mut session).required("load initial source adopt");
        assert_eq!(
            initial.adopt.active_file_identity,
            Some(("tracked.txt".to_owned(), "weaponize-p2".to_owned()))
        );
        assert!(
            initial
                .adopt
                .file_identities
                .contains(&("unselected.txt".to_owned(), "default".to_owned())),
            "initial inventory must include unselected.txt in default: {:?}",
            initial.adopt.file_identities
        );

        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (commands, worker) =
            spawn_native_source_runtime(session, pending.clone()).required("start source runtime");
        let (ready_tx, ready_rx) = mpsc::channel();
        commands
            .send(soda_windows::SourceLiveCommand::FileAction {
                owner: soda_windows::NativeActionOwner {
                    source_identity: initial.source_identity.clone(),
                    generation: initial.adopt.generation,
                    binding_revision: initial.binding_revision,
                    inventory_revision: initial.inventory_revision,
                    file: "tracked.txt".to_owned(),
                    changelist: "weaponize-p2".to_owned(),
                    old_content: "before\n".to_owned(),
                    new_content: "initial worktree body\n".to_owned(),
                },
                context: None,
                action: soda_ui_contract::NativeFileAction::Inspect,
                reply: ready_tx,
            })
            .required("synchronize runtime loop and filesystem watcher");
        ready_rx
            .recv_timeout(NATIVE_TEST_TIMEOUT)
            .required("runtime worker must enter command loop before assign");

        let assign_unselected = crate::render_non_interactive_at(
            &fixture.0,
            ["assign", "-c", "weaponize-p2", "unselected.txt"],
        );
        assert_eq!(
            assign_unselected.exit_code, 0,
            "external assign must succeed: {}",
            assign_unselected.stdout
        );

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut refreshed = None;
        while Instant::now() < deadline {
            if let Some(adopt) = pending.lock().required("native adopt queue").pop_front() {
                if adopt.inventory_revision > initial.inventory_revision {
                    refreshed = Some(adopt);
                    break;
                }
            }
            thread::yield_now();
        }
        let refreshed = match refreshed {
            Some(adopt) => adopt,
            None => {
                let _ = commands.send(soda_windows::SourceLiveCommand::Shutdown);
                let _ = worker.join();
                panic!(
                    "live watcher must refresh inventory after external changelist assignment \
                     (inventory_revision stayed at {})",
                    initial.inventory_revision
                );
            }
        };

        assert!(
            refreshed
                .adopt
                .file_identities
                .contains(&("unselected.txt".to_owned(), "weaponize-p2".to_owned())),
            "refreshed inventory must advertise unselected.txt under weaponize-p2: {:?}",
            refreshed.adopt.file_identities
        );
        assert!(
            !refreshed
                .adopt
                .file_identities
                .contains(&("unselected.txt".to_owned(), "default".to_owned())),
            "refreshed inventory must not retain stale default owner: {:?}",
            refreshed.adopt.file_identities
        );

        let target_index = refreshed
            .adopt
            .file_identities
            .iter()
            .position(|identity| identity.0 == "unselected.txt" && identity.1 == "weaponize-p2")
            .required("locate reassigned file in refreshed inventory");
        commands
            .send(soda_windows::SourceLiveCommand::Select {
                index: target_index,
                generation: refreshed.adopt.generation,
                source_identity: refreshed.source_identity.clone(),
                file_identity: Some(("unselected.txt".to_owned(), "weaponize-p2".to_owned())),
                binding_revision: refreshed.binding_revision,
                inventory_revision: refreshed.inventory_revision,
            })
            .required("select reassigned file under new owner");

        let select_deadline = Instant::now() + NATIVE_TEST_TIMEOUT;
        let selected_adopt = loop {
            if let Some(adopt) = pending.lock().required("native adopt queue").pop_front() {
                break adopt;
            }
            assert!(
                Instant::now() < select_deadline,
                "selecting reassigned file must publish an adopt"
            );
            thread::yield_now();
        };

        commands
            .send(soda_windows::SourceLiveCommand::Shutdown)
            .required("stop source runtime");
        worker
            .join()
            .required("join source runtime")
            .required("source runtime succeeds");

        let selected_file = &selected_adopt.adopt.files[selected_adopt.adopt.selected];
        assert_eq!(selected_file.path, "unselected.txt");
        assert_eq!(selected_file.notice, None);
        assert_eq!(selected_file.old.text(), "before\n");
        assert_eq!(selected_file.new.text(), "unselected modified body\n");
        assert_eq!(
            selected_file.change_status(),
            soda_ui_contract::FileStatus::Modified
        );
    }

    #[test]
    fn native_source_adopt_preserves_commit_author_and_date_metadata() {
        let fixture = live_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &[]).required("open live");
        session
            .prepare_initial_presentation()
            .required("prepare initial presentation");
        let _ = session
            .refresh_history_catalogue()
            .required("load history sources");
        let adopt = native_source_adopt(&mut session).required("adopt with history metadata");
        assert!(
            !adopt.sources.is_empty(),
            "history sources must be populated after load_sources"
        );
        let first = &adopt.sources[0];
        assert_eq!(first.author.as_deref(), Some("Review Test"));
        let date = first.date.as_deref().required("commit ISO date");
        assert!(
            date.len() >= 10 && date.contains('-'),
            "expected ISO date string, got {date}"
        );
    }

    #[test]
    fn vdiff_window_placement_round_trips_and_rejects_corrupt_or_invalid_files() {
        let root = std::env::temp_dir().join(format!("soda-vdiff-placement-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).required("create placement test root");
        let path = root.join(".sd").join("vdiff-window.json");

        assert_eq!(
            load_vdiff_window_placement_from_path(&path).required("missing file returns None"),
            None
        );

        let expected = soda_windows::WindowPlacement {
            x: -1200,
            y: 80,
            width: 1120,
            height: 780,
            maximized: true,
        };
        save_vdiff_window_placement_to_path(&path, expected).required("save placement");
        assert_eq!(
            load_vdiff_window_placement_from_path(&path).required("reload saved placement"),
            Some(expected)
        );

        fs::write(&path, "{not json").required("write corrupt json");
        assert!(load_vdiff_window_placement_from_path(&path).is_err());

        fs::write(
            &path,
            r#"{"version":99,"x":0,"y":0,"width":800,"height":600,"maximized":false}"#,
        )
        .required("write unsupported version");
        assert!(load_vdiff_window_placement_from_path(&path).is_err());

        fs::write(
            &path,
            r#"{"version":1,"x":0,"y":0,"width":0,"height":600,"maximized":false}"#,
        )
        .required("write invalid width");
        assert!(load_vdiff_window_placement_from_path(&path).is_err());

        fs::write(
            &path,
            r#"{"version":1,"x":0,"y":0,"width":800,"height":600,"maximized":false,"extra":true}"#,
        )
        .required("write unknown field");
        assert!(load_vdiff_window_placement_from_path(&path).is_err());

        let _ = fs::remove_dir_all(&root);
    }
}

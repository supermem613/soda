#[cfg(all(test, windows))]
mod tests {
    use super::super::{native_source_adopt, spawn_native_source_runtime};
    use crate::review_native_session::NativeReviewSession;
    use crate::sidecar::OpenedFile;
    use crate::test_support::Required;
    use crate::workspace_paths::WorkspacePaths;
    use crate::workspace_store::WorkspaceStore;
    use git2::{Repository, Signature};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{
        mpsc::{self, Receiver},
        Arc, Mutex,
    };
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};
    use uuid::Uuid;

    const REFRESHED_BODY: &str = "WATCHER-REFRESHED-BODY-ORACLE-7A31";
    // The full watcher-to-presentation test took 0.72 s; keep the existing 10 s STA margin.
    const NATIVE_TEST_TIMEOUT: Duration = Duration::from_secs(10);

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn live_repo() -> Fixture {
        let root =
            std::env::temp_dir().join(format!("soda-native-refresh-chain-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create live fixture");
        let repository = Repository::init(&root).expect("initialize git repository");
        let mut index = repository.index().expect("read index");
        for path in ["tracked.txt", "unselected.txt", "new-file.txt"] {
            fs::write(root.join(path), "before\n").required("write committed content");
            index.add_path(Path::new(path)).required("add fixture");
        }
        index.write().expect("persist index");
        let tree = repository
            .find_tree(index.write_tree().expect("write tree"))
            .expect("read tree");
        let signature =
            Signature::now("Review Test", "review@example.invalid").expect("create signature");
        repository
            .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
            .expect("commit fixture");
        let have_rev = tree
            .get_path(Path::new("tracked.txt"))
            .expect("read fixture blob")
            .id()
            .to_string();
        crate::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
            .expect("initialize soda workspace");
        fs::write(root.join("tracked.txt"), "initial worktree body\n")
            .expect("write worktree change");
        let status =
            crate::status::run(&["--summary".to_owned()], &root).expect("read fixture worktree");
        let worktree = status["summary"]["worktree"]
            .as_str()
            .expect("fixture worktree name");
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
                },
                "2026-01-01T00:00:00.000Z",
            )
            .expect("open pending working-set file");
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
                .expect("native viewer thread is present")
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
            if let Err(error) = soda_native_test_support::close_review_frame(self.pid) {
                eprintln!("native refresh-chain cleanup could not post WM_CLOSE: {error}");
            }
            match self.done.recv_timeout(NATIVE_TEST_TIMEOUT) {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    eprintln!("native refresh-chain viewer exited with error: {error}");
                }
                Err(error) => {
                    eprintln!("native refresh-chain viewer did not stop during cleanup: {error}");
                }
            }
            if let Some(thread) = self.thread.take() {
                if thread.join().is_err() {
                    eprintln!("native refresh-chain viewer thread panicked during cleanup");
                }
            }
            self.ended = true;
        }
    }

    fn start_viewer(
        session: NativeReviewSession,
        initial: soda_windows_ui::SourceViewerAdopt,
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
            .expect("native source adopt queue")
            .front()
            .cloned()
            .expect("initial native source adopt");
        let runtime = soda_windows_ui::SourceRuntime {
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
                let result = soda_windows_ui::run_live_sources_supervised(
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
                let _ = commands.send(soda_windows_ui::SourceLiveCommand::Shutdown);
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
    fn ordinary_durable_navigation_reaches_the_native_actor_tick() -> Result<(), String> {
        let fixture = live_repo();
        let mut session = NativeReviewSession::open_live(&fixture.0, &[])
            .required("open live navigation session");
        native_source_adopt(&mut session).required("load initial native navigation state");
        let session_id = session
            .snapshot()
            .session_id
            .clone()
            .expect("live navigation session id");
        let pending = Arc::new(Mutex::new(std::collections::VecDeque::new()));
        let (commands, worker) =
            spawn_native_source_runtime(session, pending.clone()).required("start native actor");

        let args = vec![
            "navigate".to_owned(),
            session_id,
            "-f".to_owned(),
            "tracked.txt".to_owned(),
            "-l".to_owned(),
            "2".to_owned(),
        ];
        let accepted = match crate::review_command::run(&args, &fixture.0) {
            Ok(accepted) => accepted,
            Err(error) => return Err(format!("ordinary navigation request failed: {error:?}")),
        };
        assert_eq!(accepted["status"], "accepted");
        let command_id = accepted["commandId"]
            .as_str()
            .expect("ordinary navigation command id")
            .to_owned();

        let deadline = Instant::now() + NATIVE_TEST_TIMEOUT;
        let adopt = loop {
            if let Some(adopt) = pending
                .lock()
                .required("native navigation adopt queue")
                .pop_front()
            {
                if adopt.adopt.navigation_command_id.as_deref() == Some(command_id.as_str()) {
                    break adopt;
                }
            }
            assert!(
                Instant::now() < deadline,
                "ordinary durable navigation must reach the native actor tick"
            );
            thread::yield_now();
        };
        assert_eq!(
            adopt.adopt.navigation_command_id.as_deref(),
            Some(command_id.as_str())
        );
        assert_eq!(adopt.adopt.destination_line, Some(2));
        assert_eq!(
            adopt.adopt.files[adopt.adopt.selected].path.as_str(),
            "tracked.txt"
        );

        commands
            .send(soda_windows_ui::SourceLiveCommand::Shutdown)
            .required("stop native actor");
        worker
            .join()
            .map_err(|_| "native actor thread panicked".to_owned())??;
        Ok(())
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
            .send(soda_windows_ui::SourceLiveCommand::Refresh)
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
                .send(soda_windows_ui::SourceLiveCommand::Select {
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
            .send(soda_windows_ui::SourceLiveCommand::Shutdown)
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
            .expect("reserve owned in-process native desktop");
        let fixture = live_repo();
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-set session");
        let initial = native_source_adopt(&mut session).expect("create initial source adopt");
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
            .expect("native viewer should finish startup");

        let initial_event = wait_for_event(&diagnostics_rx, "initial native adoption", |event| {
            event.contains("native live-observe: stage=adopt ")
        })
        .expect("initial source should be adopted");
        let initial_generation =
            event_number(&initial_event, "generation").expect("initial generation");
        let initial_presentation =
            event_number(&initial_event, "presentation").expect("initial presentation");

        fs::write(fixture.0.join("tracked.txt"), format!("{REFRESHED_BODY}\n"))
            .expect("write refreshed source body");
        let refreshed_adopt = wait_for_event(&diagnostics_rx, "watcher source adoption", |event| {
            event.contains("native live-observe: stage=adopt ")
                && (event_number(event, "generation")
                    .is_some_and(|generation| generation > initial_generation)
                    || event_number(event, "presentation")
                        .is_some_and(|presentation| presentation > initial_presentation))
        })
        .expect("filesystem watcher should refresh and adopt the changed source");
        let generation = event_number(&refreshed_adopt, "generation").expect("new generation");
        let adopt_presentation =
            event_number(&refreshed_adopt, "presentation").expect("new presentation");
        let body_presentation =
            wait_for_event(&diagnostics_rx, "refreshed body replacement", |event| {
                event.contains("native live-observe: stage=replace-presentation ")
                    && event_number(event, "generation") == Some(generation)
                    && event_number(event, "presentation")
                        .is_some_and(|presentation| presentation >= adopt_presentation)
                    && event_number(event, "documentChars").is_some_and(|characters| characters > 0)
            })
            .expect("refreshed source body should replace the loading presentation");
        let presentation =
            event_number(&body_presentation, "presentation").expect("body presentation");

        let presented = wait_for_event(
            &diagnostics_rx,
            "successful presentation of the refreshed source",
            |event| {
                event.contains("native live-observe: stage=presented ")
                    && event_number(event, "generation") == Some(generation)
                    && event_number(event, "presentation") == Some(presentation)
            },
        )
        .expect("refreshed source should reach successful native presentation");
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
            .expect("native viewer should close and stop its runtime cleanly");
        Ok(())
    }
}

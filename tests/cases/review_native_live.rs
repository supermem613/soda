#![cfg(windows)]

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const NATIVE_LIVE_TIMEOUT: Duration = Duration::from_secs(60);

use git2::{Oid, Repository, Signature};
use soda_rs::review_sessions::{self, ReviewRuntimeKind};
use soda_rs::sidecar::OpenedFile;
use soda_rs::workspace_paths::WorkspacePaths;
use soda_rs::workspace_store::WorkspaceStore;
use uuid::Uuid;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::remove_dir_all(&self.0) {
                Ok(()) => return,
                Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                    std::thread::yield_now();
                }
                Err(_) => {
                    let _ = fs::remove_dir_all(&self.0);
                    return;
                }
            }
        }
    }
}

fn live_repo() -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-live-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create live fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("tracked.txt"), "before\n").expect("write committed content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("add fixture");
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
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join("tracked.txt"), "after\n").expect("write worktree change");
    let status = soda_rs::status::run(&["--summary".to_owned()], &root).expect("read worktree");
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

const LIVE_FIRST_SOURCE: &str = "LIVE-FIRST-SOURCE-ORACLE-9B21";
const LIVE_SECOND_SOURCE: &str = "LIVE-SECOND-SOURCE-ALPHA-7F3C";
const LIVE_FIRST_REFRESHED: &str = "LIVE-FIRST-REFRESHED-ORACLE-C4D8";
const LIVE_THIRD_CL: &str = "LIVE-THIRD-CL-ORACLE-E1A2";
const LIVE_STREAM_TIP: &str = "LIVE-STREAM-TIP-ORACLE-A7F1";
const LIVE_COMMAND_JSON_SOURCE: &str = "LIVE-COMMAND-JSON-ORACLE-B4E1";
const LIVE_COMMAND_JSON_REFRESHED: &str = "LIVE-COMMAND-JSON-REFRESHED-9C2A";
const LIVE_SOURCE_NOTICE: &str = "LIVE-SOURCE-NOTICE-ORACLE-D8F3";
const LIVE_LINE_DEST: &str = "source row 100";
const LIVE_OLD_LINE_DEST: &str = "old-only row 100";
const LIVE_SPLIT_DOCUMENT_LABEL: &str = "1 + new-side row 1";
const LIVE_OTHER_CL_SOURCE: &str = "LIVE-OTHER-CL-ORACLE-5D9A";

fn live_two_file_repo() -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-live-two-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create two-file live fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("first.txt"), "before-first\n").expect("write first committed content");
    fs::write(root.join("second.txt"), "before-second\n").expect("write second committed content");
    fs::write(root.join("third.txt"), format!("{LIVE_THIRD_CL}\n"))
        .expect("write third committed content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("first.txt"))
        .expect("add first fixture");
    index
        .add_path(Path::new("second.txt"))
        .expect("add second fixture");
    index
        .add_path(Path::new("third.txt"))
        .expect("add unopened third fixture");
    index.write().expect("persist index");
    let tree = repository
        .find_tree(index.write_tree().expect("write tree"))
        .expect("read tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
        .expect("commit fixture");
    let first_have = tree
        .get_path(Path::new("first.txt"))
        .expect("read first blob")
        .id()
        .to_string();
    let second_have = tree
        .get_path(Path::new("second.txt"))
        .expect("read second blob")
        .id()
        .to_string();
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join("first.txt"), format!("{LIVE_FIRST_SOURCE}\n"))
        .expect("write first worktree change");
    fs::write(root.join("second.txt"), format!("{LIVE_SECOND_SOURCE}\n"))
        .expect("write second worktree change");
    let status = soda_rs::status::run(&["--summary".to_owned()], &root).expect("read worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree);
    store
        .open_file(
            "default",
            OpenedFile {
                workspace_path: "first.txt".to_owned(),
                depot_path: "//depot/first.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: first_have,
                opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                auto: None,
            },
            "2026-01-01T00:00:00.000Z",
        )
        .expect("open first working-set file");
    store
        .open_file(
            "default",
            OpenedFile {
                workspace_path: "second.txt".to_owned(),
                depot_path: "//depot/second.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev: second_have,
                opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                auto: None,
            },
            "2026-01-01T00:00:00.000Z",
        )
        .expect("open second working-set file");
    Fixture(root)
}

// Test-only explicit argv, parallel to the isolated-owner protocol. This is
// not application environment configuration or a product viewer flag.
fn candidate_executable() -> Option<PathBuf> {
    std::env::args().find_map(|arg| arg.strip_prefix("native-vdiff-exe:").map(PathBuf::from))
}

fn public_sd() -> Command {
    Command::new(candidate_executable().unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_sd"))))
}

fn fixture_worktree(root: &Path) -> String {
    soda_rs::status::run(&["--summary".to_owned()], root).expect("read worktree")["summary"]
        ["worktree"]
        .as_str()
        .expect("fixture worktree name")
        .to_owned()
}

fn committed_blob(root: &Path, path: &str) -> String {
    Repository::open(root)
        .expect("open fixture repository")
        .head()
        .expect("read HEAD")
        .peel_to_tree()
        .expect("peel HEAD tree")
        .get_path(Path::new(path))
        .expect("read committed blob")
        .id()
        .to_string()
}

fn open_pending_path(root: &Path, worktree: &str, path: &str, have_rev: String) {
    WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree)
        .open_file(
            "default",
            OpenedFile {
                workspace_path: path.to_owned(),
                depot_path: format!("//depot/{path}"),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "2026-01-01T00:00:00.000Z".to_owned(),
                auto: None,
            },
            "2026-01-01T00:00:00.000Z",
        )
        .expect("open pending membership");
}

fn live_named_opened_repo(file_name: &str, committed: &str, opened: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-live-named-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create named live fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join(file_name), committed).expect("write committed content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new(file_name))
        .expect("add named fixture");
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
        .get_path(Path::new(file_name))
        .expect("read fixture blob")
        .id()
        .to_string();
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join(file_name), opened).expect("write worktree change");
    let worktree = fixture_worktree(&root);
    open_pending_path(&root, &worktree, file_name, have_rev);
    Fixture(root)
}

fn live_test_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> soda_ui_contract::ViewerAdopt {
    let snapshot = session.snapshot();
    let selected = snapshot
        .selected
        .as_ref()
        .and_then(|(path, cl)| {
            snapshot
                .files
                .iter()
                .position(|file| &file.path == path && &file.cl == cl)
        })
        .unwrap_or(0);
    let mut files = Vec::new();
    for file in &snapshot.files {
        let is_selected = snapshot
            .selected
            .as_ref()
            .is_some_and(|(path, cl)| path == &file.path && cl == &file.cl);
        if is_selected {
            if let Some(record) = session
                .hydrate_selected(snapshot.generation)
                .expect("hydrate selected for test adopt")
            {
                files.push(
                    soda_rs::review_display::project_captured_file(&record)
                        .expect("project selected live file"),
                );
                continue;
            }
        }
        files.push(
            soda_rs::review_display::project_captured_file(&serde_json::json!({
                "kind": "file",
                "path": file.path,
            }))
            .expect("project stub live file"),
        );
    }
    soda_ui_contract::ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: false,
        error: None,
        files,
        selected,
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )
    .expect("live test adopt identities must match files")
}

fn live_unhydrated_selected_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> soda_ui_contract::ViewerAdopt {
    let snapshot = session.snapshot();
    assert!(
        session
            .hydrate_selected(0)
            .expect("stale generation hydrate probe")
            .is_none(),
        "generation 0 must leave the selected file unhydrated"
    );
    let selected = snapshot
        .selected
        .as_ref()
        .and_then(|(path, cl)| {
            snapshot
                .files
                .iter()
                .position(|file| &file.path == path && &file.cl == cl)
        })
        .expect("unhydrated adopt requires an actor-selected file");
    let files = snapshot
        .files
        .iter()
        .map(|file| {
            soda_rs::review_display::project_captured_file(&serde_json::json!({
                "kind": "file",
                "path": file.path,
            }))
            .expect("project production unhydrated selected stub")
        })
        .collect();
    soda_ui_contract::ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: false,
        error: None,
        files,
        selected,
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )
    .expect("unhydrated adopt identities must match files")
}

fn live_runtime(
    adopt: &soda_ui_contract::ViewerAdopt,
    commands: mpsc::Sender<soda_windows_ui::LiveCommand>,
    pending: Arc<Mutex<VecDeque<soda_ui_contract::ViewerAdopt>>>,
) -> soda_windows_ui::LiveRuntime {
    soda_windows_ui::LiveRuntime {
        generation: adopt.generation,
        commands,
        pending,
        active_file_identity: adopt.active_file_identity.clone(),
        file_identities: adopt.file_identities.clone(),
    }
}

fn live_test_adopt_with_navigation(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> soda_ui_contract::ViewerAdopt {
    let mut adopt = live_test_adopt(session);
    if let Some((command_id, line)) = session.pending_visible_navigation() {
        adopt.navigation_command_id = Some(command_id.clone());
        adopt.destination_line = *line;
    }
    adopt
}

fn live_adopt_from_held_hydrate(
    session: &soda_rs::review_native_session::NativeReviewSession,
    held: &serde_json::Value,
) -> soda_ui_contract::ViewerAdopt {
    let snapshot = session.snapshot();
    let selected = snapshot
        .selected
        .as_ref()
        .and_then(|(path, cl)| {
            snapshot
                .files
                .iter()
                .position(|file| &file.path == path && &file.cl == cl)
        })
        .unwrap_or(0);
    let mut files = Vec::new();
    for file in &snapshot.files {
        let is_selected = snapshot
            .selected
            .as_ref()
            .is_some_and(|(path, cl)| path == &file.path && cl == &file.cl);
        if is_selected {
            files.push(
                soda_rs::review_display::project_captured_file(held)
                    .expect("project held actor hydrate"),
            );
            continue;
        }
        files.push(
            soda_rs::review_display::project_captured_file(&serde_json::json!({
                "kind": "file",
                "path": file.path,
            }))
            .expect("project stub live file"),
        );
    }
    let mut adopt = soda_ui_contract::ViewerAdopt {
        generation: snapshot.generation.max(1),
        loading: false,
        error: None,
        files,
        selected,
        destination_line: None,
        navigation_command_id: None,
        active_file_identity: None,
        file_identities: Vec::new(),
    }
    .with_identities(
        snapshot.selected.clone(),
        snapshot
            .files
            .iter()
            .map(|file| (file.path.clone(), file.cl.clone()))
            .collect(),
    )
    .expect("held hydrate identities must match files");
    if let Some((command_id, line)) = session.pending_visible_navigation() {
        adopt.navigation_command_id = Some(command_id.clone());
        adopt.destination_line = *line;
    }
    adopt
}

fn viewer_running(pid: u32) -> bool {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    processes.process(pid).is_some()
}

fn wait_in_process_sta(
    done_rx: &mpsc::Receiver<Result<(), String>>,
    deadline: Instant,
) -> Option<Result<(), String>> {
    loop {
        match done_rx.try_recv() {
            Ok(result) => return Some(result),
            Err(mpsc::TryRecvError::Empty) => {
                if Instant::now() >= deadline {
                    return None;
                }
                thread::yield_now();
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                panic!("in-process live STA dropped the completion channel");
            }
        }
    }
}

fn wait_live_ready(
    ready_rx: &mpsc::Receiver<u32>,
    done_rx: &mpsc::Receiver<Result<(), String>>,
) -> u32 {
    match ready_rx.recv() {
        Ok(thread) => thread,
        Err(_) => {
            let sta = wait_in_process_sta(done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT);
            panic!("in-process live STA became ready: RecvError; sta={sta:?}");
        }
    }
}

struct InProcessLiveFrame<'lease> {
    pid: u32,
    closed: bool,
    ended: bool,
    _desktop: &'lease soda_native_test_support::ActiveDesktop,
    done_rx: &'lease mpsc::Receiver<Result<(), String>>,
}

impl<'lease> InProcessLiveFrame<'lease> {
    fn new(
        pid: u32,
        desktop: &'lease soda_native_test_support::ActiveDesktop,
        done_rx: &'lease mpsc::Receiver<Result<(), String>>,
    ) -> Self {
        Self {
            pid,
            closed: false,
            ended: false,
            _desktop: desktop,
            done_rx,
        }
    }

    fn close(&mut self) -> Result<(), String> {
        if self.closed || self.ended {
            return Ok(());
        }
        soda_native_test_support::close_review_frame(self.pid)
            .map_err(|error| error.to_string())?;
        self.closed = true;
        Ok(())
    }

    fn mark_already_ended(&mut self) {
        self.closed = true;
        self.ended = true;
    }

    fn wait_ended(&mut self) -> Option<Result<(), String>> {
        if self.ended {
            return None;
        }
        let sta = wait_in_process_sta(self.done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT);
        if sta.is_some() {
            self.ended = true;
            self.closed = true;
        }
        sta
    }
}

impl<'lease> Drop for InProcessLiveFrame<'lease> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let post_error = if self.closed {
            None
        } else {
            match soda_native_test_support::close_review_frame(self.pid) {
                Ok(()) => {
                    self.closed = true;
                    None
                }
                Err(error) => Some(error.to_string()),
            }
        };
        let sta = self.wait_ended();
        if thread::panicking() {
            if let Some(error) = post_error {
                eprintln!("in-process live frame cleanup failed during panic: {error}");
            }
            match &sta {
                None => eprintln!("in-process live STA did not exit during panic cleanup"),
                Some(Err(error)) => {
                    eprintln!("in-process live STA error during panic cleanup: {error}")
                }
                Some(Ok(())) => {}
            }
            return;
        }
        match (post_error, sta) {
            (None, Some(Ok(()))) => {}
            (Some(close), Some(Ok(()))) => {
                panic!("in-process live frame cleanup failed: {close}")
            }
            (None, Some(Err(sta))) => {
                panic!("in-process live STA exited with error: {sta}")
            }
            (Some(close), Some(Err(sta))) => {
                panic!("in-process live frame cleanup failed: {close}; STA {sta}")
            }
            (None, None) => panic!("in-process live STA did not exit after WM_CLOSE"),
            (Some(close), None) => {
                panic!("in-process live frame cleanup failed: {close}; STA did not exit")
            }
        }
    }
}

fn report_sta_diagnostic(label: &str, event: &str) {
    eprintln!("in-process-sta-diagnostic label={label} {event}");
}

fn finish_sta_result(
    label: &str,
    done_tx: mpsc::Sender<Result<(), String>>,
    result: Result<(), String>,
) {
    eprintln!("in-process-sta-result label={label} result={result:?}");
    if let Err(mpsc::SendError(dropped)) = done_tx.send(result) {
        eprintln!("in-process-sta-result-dropped label={label} result={dropped:?}");
    }
}

fn sta_diagnostic_callback(label: &'static str) -> impl Fn(&str) -> Result<(), String> {
    move |event| {
        report_sta_diagnostic(label, event);
        Ok(())
    }
}

fn sta_diagnostic_callback_sink(
    label: &'static str,
    sink: Arc<Mutex<Vec<String>>>,
) -> impl Fn(&str) -> Result<(), String> {
    move |event| {
        report_sta_diagnostic(label, event);
        sink.lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(event.to_owned());
        Ok(())
    }
}

fn add_topic_stream(root: &Path, tip: Oid) {
    let status = soda_rs::status::run(&["--summary".to_owned()], root).expect("read worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let mut streams = serde_json::json!({
        "schemaVersion": 4,
        "streams": {
            "default": {
                "name": "default",
                "createdAt": "2026-01-01T00:00:00.000Z"
            },
            "topic": {
                "name": "topic",
                "createdAt": "2026-01-01T00:00:00.000Z",
                "tip": tip.to_string()
            }
        },
        "current": {}
    });
    streams["current"][worktree] = serde_json::json!("default");
    fs::write(
        root.join(".sd").join("streams.json"),
        serde_json::to_vec_pretty(&streams).expect("serialize streams.json"),
    )
    .expect("write streams.json");
    let repository = Repository::open(root).expect("open fixture repository");
    repository
        .reference(
            "refs/sd/streams/topic",
            tip,
            true,
            "native live stream fixture",
        )
        .expect("create topic stream ref");
}

fn commit_first_txt(repository: &Repository, body: &str) -> Oid {
    let parent = repository
        .head()
        .expect("read HEAD")
        .peel_to_commit()
        .expect("peel HEAD commit");
    let blob = repository.blob(body.as_bytes()).expect("write topic blob");
    let parent_tree = parent.tree().expect("read parent tree");
    let mut builder = repository
        .treebuilder(Some(&parent_tree))
        .expect("create tree builder");
    builder
        .insert("first.txt", blob, 0o100644)
        .expect("replace first.txt blob");
    let tree_id = builder.write().expect("write topic tree");
    let tree = repository.find_tree(tree_id).expect("read topic tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    repository
        .commit(None, &signature, &signature, "topic tip", &tree, &[&parent])
        .expect("commit topic tip")
}

fn wait_select_source_before_kill(
    pid: u32,
    file_name: &str,
    needle: &str,
    log_path: &std::path::Path,
    session_id: &str,
    query: &soda_native_test_support::OwnedProcessQuery,
) -> String {
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let mut last = String::new();
    let mut last_error = String::new();
    loop {
        match soda_native_test_support::select_file_and_document_text(pid, file_name) {
            Ok(text) if text.contains(needle) => return text,
            Ok(text) => last = text,
            Err(error) => last_error = error.to_string(),
        }
        if Instant::now() >= deadline {
            let exit = query.exit_code();
            let log = fs::read(log_path);
            let running = viewer_running(pid);
            let log_bytes = log.as_ref().map(Vec::len);
            let log_utf8 = log
                .as_ref()
                .ok()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            panic!(
                "select {file_name} never showed {needle}; pid={pid}; session_id={session_id}; viewer_running={running}; exit_before_kill={exit:?}; last={last}; error={last_error}; log_path={log_path:?}; log_bytes={log_bytes:?}; log_utf8={log_utf8:?}"
            );
        }
        std::thread::yield_now();
    }
}

fn stop_owned_viewer(pid: u32) {
    let pid = sysinfo::Pid::from_u32(pid);
    let mut processes = sysinfo::System::new();
    processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    if let Some(viewer) = processes.process(pid) {
        // The owned viewer may already have exited after a failed probe.
        // Still attempt PID-specific termination, then wait only when kill started.
        if viewer.kill() {
            viewer
                .wait()
                .expect("owned native live viewer exits after termination");
        }
    }
}

struct OwnedViewer(u32);

impl Drop for OwnedViewer {
    fn drop(&mut self) {
        stop_owned_viewer(self.0);
    }
}

#[test]
fn public_live_vdiff_binds_session_and_exposes_agent_inventory() {
    let fixture = live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("public live activation and owned termination reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public live vdiff");
    assert!(
        run.status.success(),
        "public live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("public live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    assert_eq!(details["window"], "native");
    assert!(
        session_id.starts_with("native-vdiff-"),
        "live session id: {session_id}"
    );
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    assert_eq!(
        bound.runtime.as_ref().map(|runtime| runtime.kind.clone()),
        Some(ReviewRuntimeKind::NativeViewer)
    );
    assert!(
        bound
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.capabilities.as_ref())
            .is_some_and(|capabilities| capabilities.iter().any(|value| value == "navigate")),
        "live runtime must advertise navigate for the agent control bridge"
    );
    drop(viewer);
}

#[test]
fn selecting_second_file_shows_exact_second_source_in_native() {
    let fixture = live_two_file_repo();
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live select reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch two-file live vdiff");
    assert!(
        run.status.success(),
        "two-file live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("two-file live launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let text = soda_native_test_support::select_file_and_document_text(pid, "second.txt");
    drop(desktop);
    drop(viewer);
    let text = text.expect("owned tree select and native document text");
    assert!(
        text.contains(LIVE_SECOND_SOURCE),
        "selecting second.txt must show exact second-file source through native, got {text}"
    );
}

#[test]
fn live_source_pane_click_keeps_viewer_running() {
    let fixture = live_repo();
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned live pane click reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch live vdiff for pane click");
    assert!(
        run.status.success(),
        "live vdiff failed before pane click: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("live pane click launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    soda_native_test_support::real_click_pane_text_for_pid(pid)
        .expect("send native source pane click");
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        assert!(
            viewer_running(pid),
            "native live viewer exited after a source pane click"
        );
        thread::yield_now();
    }
    assert!(
        viewer_running(pid),
        "native live viewer exited during the source pane stability window"
    );
    drop(desktop);
    drop(viewer);
}

#[test]
fn live_cl_membership_session_refresh_lists_new_file() {
    let fixture = live_two_file_repo();
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("CL membership desktop");
    let worktree = fixture_worktree(&fixture.0);
    let have_rev = committed_blob(&fixture.0, "third.txt");
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session before CL membership");
    assert_eq!(
        session
            .snapshot()
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["first.txt", "second.txt"]
    );
    open_pending_path(&fixture.0, &worktree, "third.txt", have_rev);
    let snapshot = session
        .refresh()
        .expect("refresh live session after CL membership");
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "third.txt" && file.cl == "default"),
        "session refresh must list the newly opened CL file, got {:?}",
        snapshot
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.cl.as_str()))
            .collect::<Vec<_>>()
    );
    assert!(
        session.select_file("third.txt", Some("default")),
        "session must select the newly opened CL file"
    );
    let record = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate newly opened CL file")
        .expect("selected CL file hydration");
    let new_content = record
        .get("newContent")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    assert!(
        new_content.contains(LIVE_THIRD_CL),
        "hydrated CL file must contain the committed third-file source, got {new_content}"
    );
}

#[test]
fn live_cl_membership_refresh_shows_new_file_source() {
    let fixture = live_two_file_repo();
    let worktree = fixture_worktree(&fixture.0);
    let have_rev = committed_blob(&fixture.0, "third.txt");
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned live CL membership reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch live vdiff for CL membership");
    assert!(
        run.status.success(),
        "CL membership live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let details = &serde_json::from_slice::<serde_json::Value>(&run.stdout)
        .expect("CL membership live launch JSON")["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let _viewer = OwnedViewer(pid);
    let log_path = std::path::PathBuf::from(
        details["logPath"]
            .as_str()
            .expect("native live worker log path"),
    );
    assert!(
        log_path.is_file(),
        "native live worker log must be retained"
    );
    let session_id = details["sessionId"].as_str().unwrap_or("").to_owned();
    let query = soda_native_test_support::OwnedProcessQuery::open(pid)
        .expect("open owned viewer query handle before membership write");
    let initial = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial current-file native source");
    assert!(
        initial.contains(LIVE_FIRST_SOURCE),
        "CL fixture must first show the selected first-file source, got {initial}"
    );
    open_pending_path(&fixture.0, &worktree, "third.txt", have_rev);
    soda_native_test_support::refresh_source_for_pid(pid)
        .expect("refresh live CL membership with F5");
    assert!(
        viewer_running(pid),
        "CL membership write must keep the live viewer process"
    );
    let text = wait_select_source_before_kill(
        pid,
        "third.txt",
        LIVE_THIRD_CL,
        &log_path,
        &session_id,
        &query,
    );
    drop(desktop);
    assert!(
        text.contains(LIVE_THIRD_CL),
        "CL membership refresh must show the newly opened file source through native, got {text}"
    );
}

#[test]
fn live_stream_ref_refresh_shows_updated_tip_source() {
    let fixture = live_two_file_repo();
    let repository = Repository::open(&fixture.0).expect("open stream fixture");
    let initial_tip = commit_first_txt(&repository, "LIVE-STREAM-INITIAL-TIP-C4D8\n");
    add_topic_stream(&fixture.0, initial_tip);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned live stream-ref reservation");
    let run = public_sd()
        .args(["vdiff", "-s", "topic"])
        .current_dir(&fixture.0)
        .output()
        .expect("launch stream live vdiff");
    assert!(
        run.status.success(),
        "stream live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let pid = serde_json::from_slice::<serde_json::Value>(&run.stdout)
        .expect("stream live launch JSON")["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let _viewer = OwnedViewer(pid);
    let initial =
        soda_native_test_support::wait_document_contains(pid, "LIVE-STREAM-INITIAL-TIP-C4D8")
            .expect("initial stream-tip native source");
    assert!(
        initial.contains("LIVE-STREAM-INITIAL-TIP-C4D8"),
        "topic stream must first show the committed first-file body, got {initial}"
    );
    let updated = commit_first_txt(&repository, &format!("{LIVE_STREAM_TIP}\n"));
    repository
        .find_reference("refs/sd/streams/topic")
        .expect("read topic ref")
        .set_target(updated, "move topic stream tip")
        .expect("update topic stream ref");
    soda_native_test_support::refresh_source_for_pid(pid)
        .expect("refresh stream-tip source with F5");
    let refreshed = soda_native_test_support::wait_document_contains(pid, LIVE_STREAM_TIP);
    drop(desktop);
    let refreshed = refreshed.expect("passive native document after stream-ref refresh");
    assert!(
        refreshed.contains(LIVE_STREAM_TIP),
        "stream ref refresh must show the updated tip source through native without changing worktree text, got {refreshed}"
    );
    let worktree =
        fs::read_to_string(fixture.0.join("first.txt")).expect("read worktree first.txt");
    assert!(
        worktree.contains(LIVE_FIRST_SOURCE),
        "stream-ref proof requires unchanged worktree text, got {worktree}"
    );
}

#[test]
fn pending_navigate_shows_exact_second_source_in_native() {
    let fixture = live_two_file_repo();
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live launch reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch two-file live vdiff for navigate");
    assert!(
        run.status.success(),
        "navigate live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("navigate live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    assert_eq!(
        native_navigate(&fixture.0, &session_id, "second.txt", "1")["status"],
        "accepted"
    );
    let command_path = bound.dir.join("runtime").join("command.json");
    let command_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let command = loop {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&command_path).expect("read navigate command"),
        )
        .expect("parse navigate command");
        if command["status"] == "applied" || Instant::now() >= command_deadline {
            break command;
        }
        std::thread::yield_now();
    };
    let text = soda_native_test_support::wait_document_contains(pid, LIVE_SECOND_SOURCE);
    drop(desktop);
    drop(viewer);
    assert_eq!(
        command["status"], "applied",
        "worker must consume navigate before native proof, got {command}"
    );
    let text = text.expect("passive native document after navigate");
    assert!(
        text.contains(LIVE_SECOND_SOURCE),
        "pending navigate must show exact second-file source through native, got {text}"
    );
}

#[test]
fn pending_navigate_shows_exact_destination_line_in_visible_range() {
    let opened = (1..=100)
        .map(|index| format!("source row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", "before\n", &opened);
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live launch reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch long-source live vdiff for line navigate");
    assert!(
        run.status.success(),
        "line-navigate live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("line-navigate live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    let loaded = soda_native_test_support::wait_document_contains(pid, LIVE_LINE_DEST);
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    let loaded = loaded.expect("full document must contain the destination source before navigate");
    assert!(
        loaded.contains(LIVE_LINE_DEST),
        "long-source fixture must load the destination line in the document, got {loaded}"
    );
    assert_eq!(
        native_navigate(&fixture.0, &session_id, "visible.txt", "100")["status"],
        "accepted"
    );
    let command_path = bound.dir.join("runtime").join("command.json");
    let command_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (command, visible) = loop {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&command_path).expect("read line navigate command"),
        )
        .expect("parse line navigate command");
        if command["status"] == "applied" {
            let visible = soda_native_test_support::visible_text_for_pid(pid);
            break (command, visible);
        }
        if Instant::now() >= command_deadline {
            break (command, soda_native_test_support::visible_text_for_pid(pid));
        }
        std::thread::yield_now();
    };
    drop(desktop);
    drop(viewer);
    assert_eq!(
        command["status"], "applied",
        "worker must consume line navigate before visible-range proof, got {command}"
    );
    let visible = visible.expect("visible ranges after applied line navigate");
    assert!(
        visible.contains(LIVE_LINE_DEST),
        "applied line navigate must place the destination in the visible native range, got {visible}; command {command}"
    );
}

#[test]
fn public_navigate_rejects_missing_destination_and_keeps_confirmed_source() {
    let opened = (1..=100)
        .map(|index| format!("source row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", "before\n", &opened);
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live launch reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch long-source live vdiff for missing line");
    assert!(
        run.status.success(),
        "missing-line live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("missing-line live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    let loaded = soda_native_test_support::wait_document_contains(pid, LIVE_LINE_DEST);
    let loaded = loaded.expect("full document must contain confirmed source before missing line");
    assert!(
        loaded.contains(LIVE_LINE_DEST),
        "long-source fixture must load confirmed text before missing-line navigate, got {loaded}"
    );
    let shown = phase3_review(&fixture.0, &["show", &session_id, "-f", "visible.txt"]);
    let rejected = public_sd()
        .arg("review")
        .args([
            "navigate",
            &session_id,
            "-f",
            "visible.txt",
            "-l",
            "999",
            "-i",
            shown["sourceId"].as_str().expect("focused source"),
            "-g",
            shown["generation"].as_str().expect("focused generation"),
        ])
        .current_dir(&fixture.0)
        .output()
        .expect("request missing native destination");
    let command: serde_json::Value =
        serde_json::from_slice(&rejected.stdout).expect("rejected navigation JSON");
    let confirmed = soda_native_test_support::document_text_for_pid(pid);
    drop(desktop);
    drop(viewer);
    assert_eq!(
        rejected.status.code(),
        Some(1),
        "missing destination must be refused, got {command}"
    );
    assert!(
        command["error"]
            .as_str()
            .expect("navigation refusal")
            .contains("line is outside the exact source"),
        "missing destination refusal: {command}"
    );
    let confirmed = confirmed.expect("confirmed document after missing-line navigate");
    assert!(
        confirmed.contains(LIVE_LINE_DEST),
        "Failed destination must keep confirmed source text, got {confirmed}"
    );
}

#[test]
fn public_commit_source_shows_committed_text_in_native() {
    let fixture = live_two_file_repo();
    let head = Repository::open(&fixture.0)
        .expect("open live fixture")
        .head()
        .expect("read HEAD")
        .peel_to_commit()
        .expect("peel HEAD commit")
        .id()
        .to_string();
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned commit-source launch reservation");
    let run = public_sd()
        .args(["vdiff", "-c", &head])
        .current_dir(&fixture.0)
        .output()
        .expect("launch commit-source live vdiff");
    assert!(
        run.status.success(),
        "commit-source live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let pid = serde_json::from_slice::<serde_json::Value>(&run.stdout)
        .expect("commit-source live launch JSON")["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let text = soda_native_test_support::wait_document_contains(pid, "before-first");
    drop(desktop);
    drop(viewer);
    let text = text.expect("commit-source native document");
    assert!(
        text.contains("before-first"),
        "commit source must show the committed first-file body through native, got {text}"
    );
}

#[test]
fn public_missing_stream_is_a_visible_source_error() {
    let fixture = live_repo();
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("missing-stream desktop");
    let run = public_sd()
        .args(["vdiff", "-s", "missing-stream"])
        .current_dir(&fixture.0)
        .output()
        .expect("run missing-stream live vdiff");
    assert_eq!(run.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("missing-stream"),
        "source error must name the missing stream, got {stdout}"
    );
}

#[test]
fn live_worktree_command_json_refresh_shows_new_source() {
    let fixture = live_named_opened_repo(
        "command.json",
        "before-command\n",
        &format!("{LIVE_COMMAND_JSON_SOURCE}\n"),
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned command.json source-refresh reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch command.json live vdiff");
    assert!(
        run.status.success(),
        "command.json live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let pid = serde_json::from_slice::<serde_json::Value>(&run.stdout)
        .expect("command.json live launch JSON")["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let initial = soda_native_test_support::wait_document_contains(pid, LIVE_COMMAND_JSON_SOURCE);
    let initial = initial.expect("initial command.json native source");
    assert!(
        initial.contains(LIVE_COMMAND_JSON_SOURCE),
        "command.json fixture must first show the opened worktree source, got {initial}"
    );
    fs::write(
        fixture.0.join("command.json"),
        format!("{LIVE_COMMAND_JSON_REFRESHED}\n"),
    )
    .expect("rewrite worktree command.json while the viewer stays open");
    let refreshed =
        soda_native_test_support::wait_document_contains(pid, LIVE_COMMAND_JSON_REFRESHED);
    drop(desktop);
    drop(viewer);
    let refreshed = refreshed.expect("passive native document after command.json refresh");
    assert!(
        refreshed.contains(LIVE_COMMAND_JSON_REFRESHED),
        "worktree command.json must refresh as source text, not session Navigate, got {refreshed}"
    );
    assert!(
        !refreshed.contains(LIVE_COMMAND_JSON_SOURCE),
        "refreshed command.json source must replace the previous confirmed body, got {refreshed}"
    );
}

#[test]
fn live_sta_drops_held_older_hydrate_after_newer_adopt() {
    let fixture = live_two_file_repo();
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for STA barrier");
    let held_old = live_test_adopt(&session);
    assert!(
        held_old
            .files
            .get(held_old.selected)
            .is_some_and(|file| file.new.text().contains(LIVE_FIRST_SOURCE)),
        "held older hydrate must contain the first-file source"
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process STA barrier reservation");
    let (commands, _command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&held_old, commands.clone(), pending.clone());
    let files = held_old.files.clone();
    let generation = held_old.generation;
    thread::Builder::new()
        .name("soda-native-live-sta-test".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-sta-test"),
                live,
            );
            finish_sta_result("soda-native-live-sta-test", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let initial = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        initial.contains(LIVE_FIRST_SOURCE),
        "STA host must first show the actor hydrate, got {initial}"
    );
    fs::write(
        fixture.0.join("first.txt"),
        format!("{LIVE_FIRST_REFRESHED}\n"),
    )
    .expect("rewrite first.txt for newer hydrate");
    session
        .refresh()
        .expect("refresh live session after rewrite");
    let newer = live_test_adopt(&session);
    assert!(
        newer.generation > held_old.generation,
        "refresh must advance generation before the delayed older adopt"
    );
    assert!(
        newer
            .files
            .get(newer.selected)
            .is_some_and(|file| file.new.text().contains(LIVE_FIRST_REFRESHED)),
        "newer actor hydrate must contain the rewritten first-file source"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(newer);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for newer adopt");
    let refreshed = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_REFRESHED)
        .expect("native after newer adopt");
    assert!(
        refreshed.contains(LIVE_FIRST_REFRESHED),
        "newer adopt must present rewritten source before the held older result, got {refreshed}"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(held_old);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for held older adopt");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let mut last_text = refreshed;
    loop {
        let empty = pending.lock().expect("pending adopt queue").is_empty();
        if let Ok(text) = soda_native_test_support::document_text_for_pid(pid) {
            last_text = text;
        }
        if empty
            && last_text.contains(LIVE_FIRST_REFRESHED)
            && !last_text.contains(LIVE_FIRST_SOURCE)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "STA must drop the held older hydrate and keep the newer source, pending empty={}, text={last_text}",
            pending.lock().expect("pending adopt queue").is_empty()
        );
        thread::yield_now();
    }
    live_frame.close().expect("close in-process live frame");
    let ui_result = loop {
        match done_rx.try_recv() {
            Ok(result) => break result,
            Err(mpsc::TryRecvError::Empty) => {
                assert!(
                    Instant::now() < deadline,
                    "in-process live STA must exit after WM_CLOSE"
                );
                thread::yield_now();
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                panic!("in-process live STA dropped the completion channel")
            }
        }
    };
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("in-process live STA exits after WM_CLOSE");
    assert!(
        last_text.contains(LIVE_FIRST_REFRESHED),
        "newer exact file text must remain after the held older hydrate is released, got {last_text}"
    );
    assert!(
        !last_text.contains(LIVE_FIRST_SOURCE),
        "held older hydrate must not replace the newer source, got {last_text}"
    );
}

#[test]
fn live_sta_fatal_adopt_error_ends_owned_window() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for fatal adopt");
    let initial = live_test_adopt(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process fatal-adopt reservation");
    let (commands, _command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let diagnostics = Arc::new(Mutex::new(Vec::<String>::new()));
    let diagnostic_log = diagnostics.clone();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-fatal-adopt".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback_sink("soda-native-live-fatal-adopt", diagnostic_log),
                live,
            );
            finish_sta_result("soda-native-live-fatal-adopt", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = match soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE) {
        Ok(text) => text,
        Err(error) => {
            let sta0 = done_rx.try_recv();
            let close_result = live_frame.close();
            let sta1 = match &sta0 {
                Err(mpsc::TryRecvError::Empty) => {
                    wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
                }
                Ok(_) | Err(mpsc::TryRecvError::Disconnected) => None,
            };
            let events = diagnostics
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .clone();
            panic!(
                "initial in-process native source: {error}; sta0={sta0:?}; close={close_result:?}; sta1={sta1:?}; diagnostics={events:?}"
            );
        }
    };
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show the actor hydrate, got {shown}"
    );
    let poisoner = pending.clone();
    let join = thread::Builder::new()
        .name("soda-native-live-pending-poison".to_owned())
        .spawn(move || {
            let _guard = poisoner.lock().expect("hold pending mutex");
            panic!("poison live pending for fatal adopt guard");
        })
        .expect("spawn pending-poison thread");
    assert!(
        join.join().is_err(),
        "pending mutex poison thread must panic"
    );
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for poisoned adopt");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline);
    if ui_result.is_none() {
        let _ = live_frame.close();
        let closed = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT);
        if closed.is_some() {
            live_frame.mark_already_ended();
        }
        drop(live_frame);
        drop(desktop);
        panic!(
            "fatal renderer adopt must return Err and end the owned window, still running then {closed:?}"
        );
    }
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    let error = ui_result
        .expect("in-process live STA completed")
        .expect_err("fatal renderer adopt must return Err");
    assert!(
        error.to_ascii_lowercase().contains("poison"),
        "fatal adopt Err must be the apply_live_adopt lock failure, got {error}"
    );
}

#[test]
fn live_sta_source_notice_keeps_window_and_shows_error() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for source notice");
    let initial = live_test_adopt(&session);
    assert!(
        initial
            .files
            .get(initial.selected)
            .is_some_and(|file| file.new.text().contains(LIVE_FIRST_SOURCE)),
        "source-notice adopt must start from confirmed first-file text"
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process source-notice reservation");
    let (commands, _command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-source-notice".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-source-notice"),
                live,
            );
            finish_sta_result("soda-native-live-source-notice", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    let mut notice_adopt = initial;
    notice_adopt.generation = notice_adopt.generation.saturating_add(1);
    notice_adopt.error = Some(LIVE_SOURCE_NOTICE.to_owned());
    if let Some(file) = notice_adopt.files.get_mut(notice_adopt.selected) {
        file.notice = Some(LIVE_SOURCE_NOTICE.to_owned());
    }
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(notice_adopt);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for source-notice adopt");
    let noticed = soda_native_test_support::wait_document_contains(pid, LIVE_SOURCE_NOTICE)
        .expect("native after source-notice adopt");
    assert!(
        noticed.contains(LIVE_SOURCE_NOTICE),
        "source-notice adopt must render the explicit error, got {noticed}"
    );
    assert!(
        matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "source-notice adopt must keep the owned window, STA already exited"
    );
    live_frame.close().expect("close in-process live frame");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("source-notice STA must exit Ok after WM_CLOSE");
}

#[test]
fn live_sta_source_notice_refresh_loading_shows_loading_notice() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for notice refresh loading");
    let initial = live_test_adopt(&session);
    assert!(
        initial
            .files
            .get(initial.selected)
            .is_some_and(|file| file.new.text().contains(LIVE_FIRST_SOURCE)),
        "notice refresh must start from confirmed first-file text"
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process notice refresh reservation");
    let (commands, _command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-notice-refresh".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-notice-refresh"),
                live,
            );
            finish_sta_result("soda-native-live-notice-refresh", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    let mut notice_adopt = initial;
    notice_adopt.generation = notice_adopt.generation.saturating_add(1);
    notice_adopt.error = Some(LIVE_SOURCE_NOTICE.to_owned());
    if let Some(file) = notice_adopt.files.get_mut(notice_adopt.selected) {
        file.notice = Some(LIVE_SOURCE_NOTICE.to_owned());
    }
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(notice_adopt.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for source-notice adopt");
    let noticed = soda_native_test_support::wait_document_contains(pid, LIVE_SOURCE_NOTICE)
        .expect("native after source-notice adopt");
    assert!(
        noticed.contains(LIVE_SOURCE_NOTICE),
        "UI-boundary notice adopt must render the explicit error, got {noticed}"
    );
    let loading_generation = notice_adopt
        .generation
        .checked_add(1)
        .expect("notice refresh loading generation");
    let loading = notice_adopt
        .clone()
        .with_refresh_loading(notice_adopt.selected, loading_generation)
        .expect("production refresh loading from UI-boundary notice");
    assert!(
        loading.loading,
        "production refresh loading must set typed loading"
    );
    assert_eq!(
        loading.active_file_identity, notice_adopt.active_file_identity,
        "notice refresh loading must keep the same canonical key"
    );
    assert_eq!(
        loading.files[notice_adopt.selected].notice.as_deref(),
        Some("Loading — first.txt")
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for notice refresh loading");
    let loading_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (loading_document, loading_title, loading_visible, sta_during_loading) = loop {
        let document = soda_native_test_support::document_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        let visible = soda_native_test_support::visible_text_for_pid(pid).ok();
        let sta = done_rx.try_recv();
        if document
            .as_deref()
            .is_some_and(|text| text.contains("Loading — first.txt"))
            || !matches!(sta, Err(mpsc::TryRecvError::Empty))
            || Instant::now() >= loading_deadline
        {
            break (document, title, visible, sta);
        }
        thread::yield_now();
    };
    println!(
        "notice-refresh-loading identity={:?} loading_gen={} title={:?} document={loading_document:?} visible={loading_visible:?} sta={sta_during_loading:?}",
        loading.active_file_identity,
        loading.generation,
        loading_title
    );
    assert!(
        matches!(sta_during_loading, Err(mpsc::TryRecvError::Empty)),
        "notice refresh loading must keep the owned window, STA already exited: {sta_during_loading:?}"
    );
    let loading_document =
        loading_document.expect("notice refresh loading must publish a document");
    let loading_title = loading_title.expect("notice refresh loading must publish a caption");
    let loading_visible =
        loading_visible.expect("notice refresh loading must publish visible text");
    assert!(
        loading_document.contains("Loading — first.txt"),
        "same-key notice refresh loading must show the Loading notice in the document, got {loading_document:?}"
    );
    assert_eq!(
        loading_title, "Loading — first.txt",
        "same-key notice refresh loading must show the Loading notice in the frame caption, got {loading_title}"
    );
    assert!(
        loading_visible.contains("Loading — first.txt"),
        "same-key notice refresh loading must show the Loading notice in the visible range, got {loading_visible:?}"
    );
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("notice refresh STA must exit Ok after WM_CLOSE");
}

#[test]
fn live_sta_source_notice_fails_pending_navigation() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for notice navigation");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-notice", "first.txt", 1);
    let initial = live_test_adopt(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process notice-navigation reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-notice-nav".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-notice-nav"),
                live,
            );
            finish_sta_result("soda-native-live-notice-nav", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-notice-nav-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist notice navigation ack");
                }
            }
        })
        .expect("spawn notice navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    let mut notice_adopt = initial;
    notice_adopt.generation = notice_adopt.generation.saturating_add(1);
    notice_adopt.error = Some(LIVE_SOURCE_NOTICE.to_owned());
    notice_adopt.navigation_command_id = Some("nav-notice".to_owned());
    notice_adopt.destination_line = Some(1);
    if let Some(file) = notice_adopt.files.get_mut(notice_adopt.selected) {
        file.notice = Some(LIVE_SOURCE_NOTICE.to_owned());
    }
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(notice_adopt);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for notice navigation");
    let noticed = soda_native_test_support::wait_document_contains(pid, LIVE_SOURCE_NOTICE)
        .expect("native after source-notice adopt");
    assert!(
        noticed.contains(LIVE_SOURCE_NOTICE),
        "source-notice adopt must render the explicit error, got {noticed}"
    );
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "failed");
    live_frame.close().expect("close in-process live frame");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("notice-navigation STA must exit Ok after WM_CLOSE");
    assert_eq!(
        command["status"], "failed",
        "source notice must Failed pending navigate, got {command}"
    );
}

fn write_accepted_navigate(session_dir: &Path, command_id: &str, file: &str, line: u64) {
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": command_id,
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": file, "line": line }
        }))
        .expect("serialize coverage navigate"),
    )
    .expect("write coverage navigate");
}

fn wait_command_status(path: &Path, wanted: &str) -> serde_json::Value {
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(path).expect("read coverage navigate command"),
        )
        .expect("parse coverage navigate command");
        if command["status"] == wanted || Instant::now() >= deadline {
            return command;
        }
        thread::yield_now();
    }
}

fn panic_unapplied_destination(
    precondition: &str,
    waited: &serde_json::Value,
    command_path: &Path,
    pid: u32,
    done_rx: &mpsc::Receiver<Result<(), String>>,
    live_frame: &mut InProcessLiveFrame<'_>,
    diagnostics: &Arc<Mutex<Vec<String>>>,
) -> ! {
    let sta0 = done_rx.try_recv();
    let native_visible = soda_native_test_support::visible_text_for_pid(pid);
    let native_source = soda_native_test_support::document_text_for_pid(pid);
    let current_command = fs::read_to_string(command_path);
    let close_result = live_frame.close();
    let sta1 = match &sta0 {
        Err(mpsc::TryRecvError::Empty) => {
            wait_in_process_sta(done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        }
        Ok(_) | Err(mpsc::TryRecvError::Disconnected) => None,
    };
    if sta0.is_ok() || matches!(sta0, Err(mpsc::TryRecvError::Disconnected)) || sta1.is_some() {
        live_frame.mark_already_ended();
    }
    let events = diagnostics
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone();
    panic!(
        "{precondition}, got {waited}; current={current_command:?}; sta0={sta0:?}; native_visible={native_visible:?}; native_source={native_source:?}; close={close_result:?}; sta1={sta1:?}; diagnostics={events:?}"
    );
}

#[test]
fn live_sta_generation_change_fails_stale_navigation_and_keeps_newer_source() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for stale navigation");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-stale", "first.txt", 1);
    let mut held_old = live_test_adopt(&session);
    held_old.navigation_command_id = Some("nav-stale".to_owned());
    held_old.destination_line = Some(1);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process stale-navigation reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&held_old, commands.clone(), pending.clone());
    let files = held_old.files.clone();
    let generation = held_old.generation;
    thread::Builder::new()
        .name("soda-native-live-stale-nav".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-stale-nav"),
                live,
            );
            finish_sta_result("soda-native-live-stale-nav", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-stale-nav-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist stale navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let initial = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        initial.contains(LIVE_FIRST_SOURCE),
        "STA host must first show the actor hydrate, got {initial}"
    );
    fs::write(
        fixture.0.join("first.txt"),
        format!("{LIVE_FIRST_REFRESHED}\n"),
    )
    .expect("rewrite first.txt for newer hydrate");
    session
        .lock()
        .expect("refresh session")
        .refresh()
        .expect("refresh live session after rewrite");
    let newer = live_test_adopt(&session.lock().expect("newer adopt session"));
    assert!(
        newer.generation > held_old.generation,
        "refresh must advance generation before the delayed older navigate"
    );
    assert!(
        newer
            .files
            .get(newer.selected)
            .is_some_and(|file| file.new.text().contains(LIVE_FIRST_REFRESHED)),
        "newer actor hydrate must contain the rewritten first-file source"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(newer);
        queue.push_back(held_old);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for generation-bound adopts");
    let refreshed = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_REFRESHED)
        .expect("native after newer adopt");
    assert!(
        refreshed.contains(LIVE_FIRST_REFRESHED),
        "newer adopt must present rewritten source, got {refreshed}"
    );
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "failed");
    live_frame.close().expect("close in-process live frame");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("stale-navigation STA must exit Ok after WM_CLOSE");
    assert_eq!(
        command["status"], "failed",
        "generation change during pending navigate must Failed, got {command}"
    );
    assert!(
        refreshed.contains(LIVE_FIRST_REFRESHED),
        "newer exact file text must remain after stale navigate, got {refreshed}"
    );
}

#[test]
fn live_sta_ack_send_failure_ends_owned_window_without_applied_ack() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for ack send failure");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-send", "first.txt", 1);
    let mut initial = live_test_adopt(&session);
    initial.navigation_command_id = Some("nav-send".to_owned());
    initial.destination_line = Some(1);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process ack-send reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-ack-send".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-ack-send"),
                live,
            );
            finish_sta_result("soda-native-live-ack-send", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    drop(command_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(initial);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for disconnected ack channel");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline);
    if ui_result.is_none() {
        let _ = live_frame.close();
        let closed = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT);
        if closed.is_some() {
            live_frame.mark_already_ended();
        }
        drop(live_frame);
        drop(desktop);
        panic!(
            "ack send failure must end the owned window, STA still running after close={closed:?}"
        );
    }
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    let ui_result = ui_result.expect("ack-send STA must finish");
    let error = ui_result.expect_err("ack send failure must surface as an explicit STA error");
    assert!(
        error.to_ascii_lowercase().contains("closed channel"),
        "ack send failure must be the disconnected command channel, got {error}"
    );
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("runtime").join("command.json"))
            .expect("read send-failure command"),
    )
    .expect("parse send-failure command");
    assert_eq!(
        command["status"], "accepted",
        "disconnected ack must leave the command accepted, got {command}"
    );
}

#[test]
fn live_sta_loading_keeps_accepted_then_hydrate_applies_destination() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for loading navigation");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    let initial = live_test_adopt(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process loading-navigation reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-load-nav".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-load-nav"),
                live,
            );
            finish_sta_result("soda-native-live-load-nav", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let command_session = session.clone();
    let pending_select = pending.clone();
    thread::Builder::new()
        .name("soda-native-live-load-nav-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                match command {
                    soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                        command_id,
                        applied,
                        error,
                    } => {
                        command_session
                            .lock()
                            .expect("ack session")
                            .acknowledge_visible_navigation(&command_id, applied, error)
                            .expect("persist loading navigation ack");
                    }
                    soda_windows_ui::LiveCommand::Select { index, generation } => {
                        let (path, cl, record) = {
                            let mut session = command_session.lock().expect("select session");
                            let snapshot = session.snapshot();
                            let file = snapshot
                                .files
                                .get(index)
                                .unwrap_or_else(|| panic!("select index {index} missing"));
                            let path = file.path.clone();
                            let cl = file.cl.clone();
                            session
                                .select_generation(&path, Some(&cl), generation)
                                .expect("actor select_generation for loading select");
                            let record = session
                                .hydrate_selected(generation)
                                .expect("actor hydrate_selected for loading select")
                                .expect("actor hydrate must return the selected fixture");
                            (path, cl, record)
                        };
                        held_tx
                            .send((index, generation, path.clone(), cl.clone(), record.clone()))
                            .expect("publish held actor hydrate");
                        release_rx
                            .recv_timeout(NATIVE_LIVE_TIMEOUT)
                            .expect("test must release held actor hydrate");
                        let adopt = {
                            let mut session = command_session.lock().expect("release session");
                            session
                                .apply_pending_navigation()
                                .expect("apply pending navigate while hydrate held")
                                .expect("accepted navigate must bind after loading");
                            live_adopt_from_held_hydrate(&session, &record)
                        };
                        pending_select
                            .lock()
                            .expect("pending adopt queue")
                            .push_back(adopt);
                        soda_windows_ui::wake_ui_thread(ui_thread)
                            .expect("wake STA for held hydrate adopt");
                    }
                    soda_windows_ui::LiveCommand::Shutdown => break,
                }
            }
        })
        .expect("spawn loading command forwarder");
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    soda_native_test_support::send_tree_selchanged(pid, 1)
        .expect("deliver TVN_SELCHANGED for second file");
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for native select");
    let (index, select_generation, path, cl, record) = held_rx
        .recv_timeout(NATIVE_LIVE_TIMEOUT)
        .expect("window Select must hold a real actor hydrate");
    let loading_notice = format!("Loading — {path}");
    println!(
        "loading-actor pid={pid} select index={index} generation={select_generation} identity=({path}, {cl})"
    );
    assert!(
        record.to_string().contains(LIVE_SECOND_SOURCE),
        "held actor hydrate must contain second.txt fixture, got {record}"
    );
    let loading_text = soda_native_test_support::wait_document_contains(pid, &loading_notice)
        .expect("native after window Loading presentation");
    assert!(
        loading_text.contains(&loading_notice),
        "window select must show real Loading, got {loading_text}"
    );
    write_accepted_navigate(&session_dir, "nav-load", &path, 1);
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("runtime").join("command.json"))
            .expect("read loading navigate command"),
    )
    .expect("parse loading navigate command");
    assert_eq!(
        command["status"], "accepted",
        "real Loading must leave navigation accepted, got {command}"
    );
    println!(
        "loading-actor loading_visible=true accepted=true identity=({path}, {cl}) generation={select_generation}"
    );
    release_tx.send(()).expect("release held actor hydrate");
    let hydrated = soda_native_test_support::wait_document_contains(pid, LIVE_SECOND_SOURCE)
        .expect("native after released actor hydrate");
    assert!(
        hydrated.contains(LIVE_SECOND_SOURCE),
        "released actor hydrate must show second.txt destination, got {hydrated}"
    );
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "applied");
    live_frame.close().expect("close in-process live frame");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let ui_result = wait_in_process_sta(&done_rx, deadline)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("loading-navigation STA must exit Ok after WM_CLOSE");
    assert_eq!(command["id"], "nav-load");
    assert_eq!(
        command["status"], "applied",
        "released actor hydrate must Applied matching navigation, got {command}"
    );
}

#[test]
fn live_sta_stale_ack_keeps_newer_command_and_applies_destination() {
    let fixture = live_two_file_repo();
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for stale-id navigation");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-old", "first.txt", 1);
    let mut held_old = live_test_adopt(&session);
    held_old.navigation_command_id = Some("nav-old".to_owned());
    held_old.destination_line = Some(1);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process stale-id reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&held_old, commands.clone(), pending.clone());
    let files = held_old.files.clone();
    let generation = held_old.generation;
    thread::Builder::new()
        .name("soda-native-live-stale-id".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-stale-id"),
                live,
            );
            finish_sta_result("soda-native-live-stale-id", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-stale-id-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("stale command id must not fail newer pending command");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
        .expect("initial in-process native source");
    assert!(
        shown.contains(LIVE_FIRST_SOURCE),
        "STA host must first show confirmed source, got {shown}"
    );
    session
        .lock()
        .expect("apply older navigate")
        .apply_pending_navigation()
        .expect("apply older navigate")
        .expect("older pending navigate exists");
    write_accepted_navigate(&session_dir, "nav-new", "second.txt", 1);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(held_old);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for older navigate adopt");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let mut newer_accepted = false;
    while Instant::now() < deadline {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(session_dir.join("runtime").join("command.json"))
                .expect("read newer command during stale ack"),
        )
        .expect("parse newer command during stale ack");
        if command["id"] == "nav-new" && command["status"] == "accepted" {
            newer_accepted = true;
            break;
        }
        thread::yield_now();
    }
    assert!(
        newer_accepted,
        "older ack must leave newer command accepted"
    );
    session
        .lock()
        .expect("apply newer navigate")
        .apply_pending_navigation()
        .expect("apply newer navigate")
        .expect("newer pending navigate exists");
    let mut newer = live_test_adopt(&session.lock().expect("newer adopt session"));
    newer.navigation_command_id = Some("nav-new".to_owned());
    newer.destination_line = Some(1);
    assert!(
        newer.files.get(newer.selected).is_some_and(
            |file| file.path == "second.txt" && file.new.text().contains(LIVE_SECOND_SOURCE)
        ),
        "newer actor hydrate must select second.txt"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(newer);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for newer destination");
    let second = soda_native_test_support::wait_document_contains(pid, LIVE_SECOND_SOURCE)
        .expect("native after newer destination");
    assert!(
        second.contains(LIVE_SECOND_SOURCE),
        "newer destination must show second.txt, got {second}"
    );
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "applied");
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("stale-id STA must exit Ok after WM_CLOSE");
    assert_eq!(command["id"], "nav-new");
    assert_eq!(
        command["status"], "applied",
        "newer visible destination must Applied, got {command}"
    );
}

#[test]
fn pending_navigate_shows_old_side_destination_line_in_visible_range() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live launch reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch old-side live vdiff");
    assert!(
        run.status.success(),
        "old-side live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("old-side live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    let loaded = soda_native_test_support::wait_document_contains(pid, LIVE_OLD_LINE_DEST);
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    let loaded =
        loaded.expect("full document must contain the old-side destination before navigate");
    assert!(
        loaded.contains(LIVE_OLD_LINE_DEST),
        "old-side fixture must load the destination line in the document, got {loaded}"
    );
    assert_eq!(
        native_navigate(&fixture.0, &session_id, "visible.txt", "100")["status"],
        "accepted"
    );
    let command_path = bound.dir.join("runtime").join("command.json");
    let command_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (command, visible) = loop {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&command_path).expect("read old-side navigate command"),
        )
        .expect("parse old-side navigate command");
        if command["status"] == "applied" {
            let visible = soda_native_test_support::visible_text_for_pid(pid);
            break (command, visible);
        }
        if Instant::now() >= command_deadline {
            break (command, soda_native_test_support::visible_text_for_pid(pid));
        }
        std::thread::yield_now();
    };
    drop(desktop);
    drop(viewer);
    assert_eq!(
        command["status"], "applied",
        "worker must apply old-side line navigate, got {command}"
    );
    let visible = visible.expect("visible ranges after applied old-side navigate");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "applied old-side navigate must place the destination in the visible native range, got {visible}; command {command}"
    );
}

#[test]
fn live_sta_duplicate_select_keeps_destination_after_applied_navigation() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for duplicate-select navigation");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-dup-100", "visible.txt", 100);
    let initial = live_test_adopt(&session);
    session
        .apply_pending_navigation()
        .expect("apply pending duplicate-select navigation")
        .expect("duplicate-select navigation must bind a snapshot");
    let nav = live_test_adopt_with_navigation(&session);
    let before_identity = session.snapshot().selected.clone();
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process duplicate-select reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-dup-sel".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-dup-sel"),
                live,
            );
            finish_sta_result("soda-native-live-dup-sel", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-dup-sel-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist duplicate-select navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(nav.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for destination adopt");
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "applied");
    assert_eq!(
        command["status"], "applied",
        "duplicate-select fixture must Applied destination 100 before reselect, got {command}"
    );
    let visible = soda_native_test_support::visible_text_for_pid(pid)
        .expect("visible ranges after applied destination");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "duplicate-select fixture must show destination 100 before reselect, got {visible}"
    );
    println!(
        "duplicate-select identity before={before_identity:?} dest_visible=true generation={}",
        nav.generation
    );
    let mut duplicate = nav.clone();
    duplicate.generation = duplicate.generation.saturating_add(1);
    duplicate.destination_line = None;
    duplicate.navigation_command_id = None;
    let same_file = duplicate
        .files
        .first()
        .cloned()
        .expect("duplicate-select fixture presents visible.txt");
    let same_identity = duplicate
        .file_identities
        .first()
        .cloned()
        .expect("duplicate-select fixture has visible.txt identity");
    duplicate.files.push(same_file);
    duplicate.file_identities.push(same_identity);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(duplicate);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for same-file second index");
    let still_visible = soda_native_test_support::wait_document_contains(pid, LIVE_OLD_LINE_DEST)
        .expect("destination must remain after same-file second index adopt");
    assert!(
        still_visible.contains(LIVE_OLD_LINE_DEST),
        "same-file second index adopt must keep destination 100, got {still_visible}"
    );
    soda_native_test_support::send_tree_selchanged(pid, 1)
        .expect("deliver TVN_SELCHANGED for the already active canonical file");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let after = loop {
        match soda_native_test_support::visible_text_for_pid(pid) {
            Ok(text) => break text,
            Err(_) if Instant::now() >= deadline => break String::new(),
            Err(_) => thread::yield_now(),
        }
    };
    let after_identity = session.lock().expect("session").snapshot().selected.clone();
    println!(
        "duplicate-select identity after={after_identity:?} dest_visible={} generation_nav={}",
        after.contains(LIVE_OLD_LINE_DEST),
        nav.generation
    );
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("duplicate-select STA must exit Ok after WM_CLOSE");
    assert!(
        after.contains(LIVE_OLD_LINE_DEST),
        "duplicate same-file select must keep destination 100 visible, got {after}; identity before={before_identity:?} after={after_identity:?}"
    );
}

#[test]
fn live_sta_same_path_different_cl_selects_other_source() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for same-path different-cl select");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-other-cl-100", "visible.txt", 100);
    let initial = live_test_adopt(&session);
    session
        .apply_pending_navigation()
        .expect("apply pending different-cl navigation")
        .expect("different-cl navigation must bind a snapshot");
    let nav = live_test_adopt_with_navigation(&session);
    let first_identity = nav
        .active_file_identity
        .clone()
        .expect("actor selected identity before different-cl select");
    let other_identity = (first_identity.0.clone(), "other".to_owned());
    let other_file = soda_rs::review_display::project_captured_file(&serde_json::json!({
        "kind": "file",
        "path": first_identity.0,
        "oldContent": format!("{LIVE_OTHER_CL_SOURCE}\n"),
        "newContent": format!("{LIVE_OTHER_CL_SOURCE}\n"),
    }))
    .expect("project other-cl live file");
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process different-cl reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-other-cl".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-other-cl"),
                live,
            );
            finish_sta_result("soda-native-live-other-cl", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    let pending_select = pending.clone();
    let mut select_adopt = nav.clone();
    select_adopt.destination_line = None;
    select_adopt.navigation_command_id = None;
    select_adopt.files.push(other_file.clone());
    select_adopt.file_identities.push(other_identity.clone());
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    thread::Builder::new()
        .name("soda-native-live-other-cl-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                match command {
                    soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                        command_id,
                        applied,
                        error,
                    } => {
                        ack_session
                            .lock()
                            .expect("ack session")
                            .acknowledge_visible_navigation(&command_id, applied, error)
                            .expect("persist different-cl navigation ack");
                    }
                    soda_windows_ui::LiveCommand::Select { index, generation } => {
                        println!(
                            "different-cl select command index={index} generation={generation}"
                        );
                        let mut adopt = select_adopt.clone();
                        adopt.generation = generation;
                        adopt.selected = index;
                        adopt.active_file_identity = adopt.file_identities.get(index).cloned();
                        pending_select
                            .lock()
                            .expect("pending adopt queue")
                            .push_back(adopt);
                        soda_windows_ui::wake_ui_thread(ui_thread)
                            .expect("wake STA for other-cl hydrate adopt");
                    }
                    soda_windows_ui::LiveCommand::Shutdown => break,
                }
            }
        })
        .expect("spawn different-cl command forwarder");
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(nav.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for destination adopt");
    let command = wait_command_status(&session_dir.join("runtime").join("command.json"), "applied");
    assert_eq!(
        command["status"], "applied",
        "different-cl fixture must Applied destination 100 before other-cl select, got {command}"
    );
    let visible = soda_native_test_support::visible_text_for_pid(pid)
        .expect("visible ranges after applied destination");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "different-cl fixture must show destination 100 before other-cl select, got {visible}"
    );
    println!(
        "different-cl identity before={first_identity:?} dest_visible=true generation={}",
        nav.generation
    );
    let mut presented = nav.clone();
    presented.generation = presented.generation.saturating_add(1);
    presented.destination_line = None;
    presented.navigation_command_id = None;
    presented.files.push(other_file);
    presented.file_identities.push(other_identity.clone());
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(presented);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for same-path other-cl index");
    let tree_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        match soda_native_test_support::tree_item_count(pid) {
            // Two file leaves and the "other" changelist group.
            Ok(3) => break,
            Ok(_) if Instant::now() >= tree_deadline => {
                panic!("same-path other-cl adopt must present two tree identities before TVN")
            }
            Err(_) if Instant::now() >= tree_deadline => {
                panic!("same-path other-cl adopt must present two tree identities before TVN")
            }
            _ => thread::yield_now(),
        }
    }
    let still_first = soda_native_test_support::wait_document_contains(pid, LIVE_OLD_LINE_DEST)
        .expect("first source must remain after same-path other-cl index adopt");
    println!(
        "different-cl before_tvn other={} dest={}",
        still_first.contains(LIVE_OTHER_CL_SOURCE),
        still_first.contains(LIVE_OLD_LINE_DEST)
    );
    soda_native_test_support::send_tree_selchanged(pid, 1)
        .expect("deliver TVN_SELCHANGED for same path different cl");
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for other-cl select adopt");
    let after = soda_native_test_support::wait_document_contains(pid, LIVE_OTHER_CL_SOURCE)
        .expect("other-cl source must hydrate after same-path different-cl select");
    println!(
        "different-cl identity after incoming={other_identity:?} other_source={}",
        after.contains(LIVE_OTHER_CL_SOURCE)
    );
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("different-cl STA must exit Ok after WM_CLOSE");
    assert!(
        after.contains(LIVE_OTHER_CL_SOURCE),
        "same-path different-cl select must hydrate the other source, got {after}; identity before={first_identity:?} incoming={other_identity:?}"
    );
}

#[test]
fn pending_navigate_shows_old_side_destination_in_split_view() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned live launch reservation");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch split old-side live vdiff");
    assert!(
        run.status.success(),
        "split old-side live vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("split old-side live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("live viewer must bind a review session")
        .to_owned();
    let loaded = soda_native_test_support::wait_document_contains(pid, LIVE_OLD_LINE_DEST)
        .expect("full document must contain the old-side destination before split");
    assert!(
        loaded.contains(LIVE_OLD_LINE_DEST),
        "old-side fixture must load the destination line before split, got {loaded}"
    );
    soda_native_test_support::send_split_command_for_pid(pid)
        .expect("toggle split before line navigate");
    let split_document =
        soda_native_test_support::wait_document_contains(pid, LIVE_SPLIT_DOCUMENT_LABEL)
            .expect("full document must contain a new-side label after split");
    assert!(
        split_document.contains(LIVE_SPLIT_DOCUMENT_LABEL),
        "split DocumentRange must show a new-side label before navigate, got {split_document}"
    );
    let log_path = details["logPath"]
        .as_str()
        .expect("native live worker log path");
    let identity = soda_native_test_support::launched_viewer_identity(pid)
        .expect("query launched viewer image path");
    let selector =
        candidate_executable().unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_sd")));
    println!(
        "native-live-observe-probe: selector={} image={} viewerPid={} clientPid={} frame={} pane={} logPath={}",
        selector.display(),
        identity.image_path,
        identity.viewer_pid,
        identity.client_pid,
        identity.frame,
        identity.pane,
        log_path
    );
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    assert_eq!(
        native_navigate(&fixture.0, &session_id, "visible.txt", "100")["status"],
        "accepted"
    );
    let command_path = bound.dir.join("runtime").join("command.json");
    let command_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (command, visible) = loop {
        let command: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&command_path).expect("read split navigate command"),
        )
        .expect("parse split navigate command");
        if command["status"] == "applied" {
            let visible = soda_native_test_support::visible_text_for_pid(pid);
            break (command, visible);
        }
        if Instant::now() >= command_deadline {
            break (command, soda_native_test_support::visible_text_for_pid(pid));
        }
        std::thread::yield_now();
    };
    drop(desktop);
    drop(viewer);
    assert_eq!(
        command["status"], "applied",
        "worker must apply split old-side line navigate, got {command}"
    );
    let visible = visible.expect("visible ranges after applied split navigate");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "split applied navigate must place the old-side destination in the visible native range, got {visible}; command {command}"
    );
}

#[test]
fn live_sta_refresh_loading_keeps_old_side_destination_in_unified_view() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for unified refresh loading");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-refresh-100", "visible.txt", 100);
    let initial = live_test_adopt(&session);
    session
        .apply_pending_navigation()
        .expect("apply pending unified refresh navigation")
        .expect("unified refresh navigation must bind a snapshot");
    let nav = live_test_adopt_with_navigation(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process unified refresh reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let diagnostics = Arc::new(Mutex::new(Vec::<String>::new()));
    let diagnostic_log = diagnostics.clone();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-refresh-uni".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback_sink("soda-native-live-refresh-uni", diagnostic_log),
                live,
            );
            finish_sta_result("soda-native-live-refresh-uni", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-refresh-uni-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist unified refresh navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(nav.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for destination adopt");
    let command_path = session_dir.join("runtime").join("command.json");
    let command = wait_command_status(&command_path, "applied");
    if command["status"] != "applied" {
        panic_unapplied_destination(
            "unified refresh fixture must Applied destination 100 before loading",
            &command,
            &command_path,
            pid,
            &done_rx,
            &mut live_frame,
            &diagnostics,
        );
    }
    let visible = soda_native_test_support::visible_text_for_pid(pid)
        .expect("visible ranges after applied destination");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "unified refresh fixture must show destination 100 before loading, got {visible}"
    );
    let loading = {
        let session = session.lock().expect("session for production loading");
        let snapshot = session.snapshot();
        let generation = snapshot
            .generation
            .checked_add(1)
            .expect("refresh loading generation");
        nav.clone()
            .with_refresh_loading(nav.selected, generation)
            .expect("production refresh loading adopt")
    };
    assert!(
        loading.loading,
        "production refresh loading must set typed loading"
    );
    assert_eq!(
        loading.files[nav.selected].notice.as_deref(),
        Some("Loading — visible.txt")
    );
    assert!(
        loading.files[nav.selected]
            .old
            .text()
            .contains(LIVE_OLD_LINE_DEST),
        "production refresh loading must keep confirmed old-side body"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for production refresh loading");
    let held = {
        let mut session = session.lock().expect("session for actor refresh");
        session.refresh().expect("actor refresh while loading held");
        let generation = session.snapshot().generation;
        session
            .hydrate_selected(generation)
            .expect("actor hydrate_selected for refresh")
            .expect("actor hydrate must return the selected fixture")
    };
    assert!(
        held.get("path")
            .and_then(|value| value.as_str())
            .is_some_and(|path| path == "visible.txt"),
        "held actor refresh hydrate must stay on visible.txt, got {held}"
    );
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (loading_visible, loading_title) = loop {
        let visible = soda_native_test_support::visible_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        let loading_shown = visible
            .as_deref()
            .is_some_and(|text| text.contains("Loading —"))
            || title
                .as_deref()
                .is_some_and(|text| text.contains("Loading —"));
        if loading_shown || Instant::now() >= deadline {
            break (visible, title);
        }
        thread::yield_now();
    };
    let loading_visible = loading_visible.expect("visible ranges after production refresh loading");
    println!(
        "unified-refresh-loading identity={:?} loading_gen={} held_path={:?} title={:?} dest_visible={}",
        loading.active_file_identity,
        loading.generation,
        held.get("path"),
        loading_title,
        loading_visible.contains(LIVE_OLD_LINE_DEST)
    );
    assert!(
        loading_visible.contains(LIVE_OLD_LINE_DEST),
        "same-file refresh loading must keep destination 100 in the published visible range, got {loading_visible}; title={loading_title:?}; identity={:?}; generation={}",
        loading.active_file_identity,
        loading.generation
    );
    assert!(
        loading_title
            .as_deref()
            .is_some_and(|title| title.contains("Loading —")),
        "same-file refresh loading must show the active loading notice in the frame caption, got {loading_title:?}"
    );
    let loaded = {
        let session = session.lock().expect("session for held hydrate adopt");
        live_adopt_from_held_hydrate(&session, &held)
    };
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loaded);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for held refresh hydrate");
    let hydrated_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let hydrated = loop {
        match soda_native_test_support::visible_text_for_pid(pid) {
            Ok(text)
                if text.contains(LIVE_OLD_LINE_DEST) || Instant::now() >= hydrated_deadline =>
            {
                break text
            }
            Ok(_) => thread::yield_now(),
            Err(_) if Instant::now() >= hydrated_deadline => break String::new(),
            Err(_) => thread::yield_now(),
        }
    };
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("unified refresh STA must exit Ok after WM_CLOSE");
    assert!(
        hydrated.contains(LIVE_OLD_LINE_DEST),
        "released same-file refresh hydrate must keep destination 100 visible, got {hydrated}"
    );
}

#[test]
fn live_sta_refresh_loading_keeps_old_side_destination_in_split_view() {
    let committed = (1..=100)
        .map(|index| format!("old-only row {index}\n"))
        .collect::<String>();
    let opened = (1..=20)
        .map(|index| format!("new-side row {index}\n"))
        .collect::<String>();
    let fixture = live_named_opened_repo("visible.txt", &committed, &opened);
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for split refresh loading");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    write_accepted_navigate(&session_dir, "nav-refresh-split-100", "visible.txt", 100);
    let initial = live_test_adopt(&session);
    session
        .apply_pending_navigation()
        .expect("apply pending split refresh navigation")
        .expect("split refresh navigation must bind a snapshot");
    let nav = live_test_adopt_with_navigation(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process split refresh reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let diagnostics = Arc::new(Mutex::new(Vec::<String>::new()));
    let diagnostic_log = diagnostics.clone();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-refresh-split".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback_sink("soda-native-live-refresh-split", diagnostic_log),
                live,
            );
            finish_sta_result("soda-native-live-refresh-split", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-refresh-split-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist split refresh navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(nav.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for destination adopt");
    let command_path = session_dir.join("runtime").join("command.json");
    let command = wait_command_status(&command_path, "applied");
    if command["status"] != "applied" {
        panic_unapplied_destination(
            "split refresh fixture must Applied destination 100 before split",
            &command,
            &command_path,
            pid,
            &done_rx,
            &mut live_frame,
            &diagnostics,
        );
    }
    let visible = soda_native_test_support::visible_text_for_pid(pid)
        .expect("visible ranges after applied destination");
    assert!(
        visible.contains(LIVE_OLD_LINE_DEST),
        "split refresh fixture must show destination 100 before split, got {visible}"
    );
    soda_native_test_support::send_split_command_for_pid(pid)
        .expect("toggle split before refresh loading");
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for split");
    let split_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let split_visible = loop {
        match soda_native_test_support::visible_text_for_pid(pid) {
            Ok(text) if text.contains(LIVE_OLD_LINE_DEST) || Instant::now() >= split_deadline => {
                break text
            }
            Ok(_) => thread::yield_now(),
            Err(_) if Instant::now() >= split_deadline => break String::new(),
            Err(_) => thread::yield_now(),
        }
    };
    assert!(
        split_visible.contains(LIVE_OLD_LINE_DEST),
        "split refresh fixture must keep destination 100 after split, got {split_visible}"
    );
    let loading = {
        let session = session.lock().expect("session for production loading");
        let snapshot = session.snapshot();
        let generation = snapshot
            .generation
            .checked_add(1)
            .expect("refresh loading generation");
        nav.clone()
            .with_refresh_loading(nav.selected, generation)
            .expect("production refresh loading adopt")
    };
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for production refresh loading");
    let held = {
        let mut session = session.lock().expect("session for actor refresh");
        session.refresh().expect("actor refresh while loading held");
        let generation = session.snapshot().generation;
        session
            .hydrate_selected(generation)
            .expect("actor hydrate_selected for refresh")
            .expect("actor hydrate must return the selected fixture")
    };
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (loading_visible, loading_title) = loop {
        let visible = soda_native_test_support::visible_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        let loading_shown = visible
            .as_deref()
            .is_some_and(|text| text.contains("Loading —"))
            || title
                .as_deref()
                .is_some_and(|text| text.contains("Loading —"));
        if loading_shown || Instant::now() >= deadline {
            break (visible, title);
        }
        thread::yield_now();
    };
    let loading_visible =
        loading_visible.expect("visible ranges after production split refresh loading");
    println!(
        "split-refresh-loading identity={:?} loading_gen={} held_path={:?} title={:?} dest_visible={}",
        loading.active_file_identity,
        loading.generation,
        held.get("path"),
        loading_title,
        loading_visible.contains(LIVE_OLD_LINE_DEST)
    );
    assert!(
        loading_visible.contains(LIVE_OLD_LINE_DEST),
        "same-file split refresh loading must keep destination 100 in the published visible range, got {loading_visible}; title={loading_title:?}"
    );
    assert!(
        loading_title
            .as_deref()
            .is_some_and(|title| title.contains("Loading —")),
        "same-file split refresh loading must show the active loading notice in the frame caption, got {loading_title:?}"
    );
    let loaded = {
        let session = session.lock().expect("session for held hydrate adopt");
        live_adopt_from_held_hydrate(&session, &held)
    };
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loaded);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for held refresh hydrate");
    let hydrated_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let hydrated = loop {
        match soda_native_test_support::visible_text_for_pid(pid) {
            Ok(text)
                if text.contains(LIVE_OLD_LINE_DEST) || Instant::now() >= hydrated_deadline =>
            {
                break text
            }
            Ok(_) => thread::yield_now(),
            Err(_) if Instant::now() >= hydrated_deadline => break String::new(),
            Err(_) => thread::yield_now(),
        }
    };
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("split refresh STA must exit Ok after WM_CLOSE");
    assert!(
        hydrated.contains(LIVE_OLD_LINE_DEST),
        "released same-file split refresh hydrate must keep destination 100 visible, got {hydrated}"
    );
}

#[test]
fn live_sta_refresh_loading_keeps_empty_confirmed_document() {
    let fixture = live_named_opened_repo("empty.txt", "", "");
    let session = soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open live session for empty refresh loading");
    let initial = live_test_adopt(&session);
    assert_eq!(
        initial
            .active_file_identity
            .as_ref()
            .map(|(path, cl)| (path.as_str(), cl.as_str())),
        Some(("empty.txt", "default")),
        "ready empty fixture must carry actor path+CL, got {:?}",
        initial.active_file_identity
    );
    assert!(
        !initial.loading,
        "ready empty fixture must be a normal presentation, loading={}",
        initial.loading
    );
    assert_eq!(
        initial.files[initial.selected].old.text(),
        "",
        "actor old side must be actual zero content"
    );
    assert_eq!(
        initial.files[initial.selected].new.text(),
        "",
        "actor new side must be actual zero content"
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process empty refresh reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-refresh-empty".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-refresh-empty"),
                live,
            );
            finish_sta_result("soda-native-live-refresh-empty", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-refresh-empty-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist empty refresh navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(initial.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for ready empty adopt");
    let ready_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (before_document, before_title) = loop {
        let document = soda_native_test_support::document_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        if (document.is_some() && title.as_deref() == Some("sd vdiff"))
            || Instant::now() >= ready_deadline
        {
            break (
                document.expect("ready empty document must publish"),
                title.expect("ready empty caption must publish"),
            );
        }
        thread::yield_now();
    };
    assert_eq!(
        before_title, "sd vdiff",
        "ready empty presentation must use the normal frame caption, got {before_title}"
    );
    assert_eq!(
        before_document, "",
        "ready empty source document must be the published empty body, got {before_document:?}"
    );
    let loading = {
        let session = session.lock().expect("session for production loading");
        let snapshot = session.snapshot();
        let generation = snapshot
            .generation
            .checked_add(1)
            .expect("refresh loading generation");
        initial
            .clone()
            .with_refresh_loading(initial.selected, generation)
            .expect("production refresh loading adopt")
    };
    assert!(
        loading.loading,
        "production refresh loading must set typed loading"
    );
    assert_eq!(
        loading.active_file_identity, initial.active_file_identity,
        "same-key refresh loading must keep ready identity"
    );
    assert_eq!(
        loading.files[initial.selected].old.text(),
        "",
        "production refresh loading must keep zero-content old body"
    );
    assert_eq!(
        loading.files[initial.selected].new.text(),
        "",
        "production refresh loading must keep zero-content new body"
    );
    assert_eq!(
        loading.files[initial.selected].notice.as_deref(),
        Some("Loading — empty.txt")
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for production refresh loading");
    let held = {
        let mut session = session.lock().expect("session for actor refresh");
        session.refresh().expect("actor refresh while loading held");
        let generation = session.snapshot().generation;
        session
            .hydrate_selected(generation)
            .expect("actor hydrate_selected for refresh")
            .expect("actor hydrate must return the selected empty fixture")
    };
    assert!(
        held.get("path")
            .and_then(|value| value.as_str())
            .is_some_and(|path| path == "empty.txt"),
        "held actor refresh hydrate must stay on empty.txt, got {held}"
    );
    let loading_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (during_document, during_title) = loop {
        let document = soda_native_test_support::document_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        if title.as_deref() == Some("Loading — empty.txt") || Instant::now() >= loading_deadline {
            break (
                document.expect("empty document must stay published during loading"),
                title.expect("loading caption must publish"),
            );
        }
        thread::yield_now();
    };
    println!(
        "empty-refresh-loading identity={:?} loading_gen={} held_path={:?} title={:?} document={during_document:?} before={before_document:?}",
        loading.active_file_identity,
        loading.generation,
        held.get("path"),
        during_title
    );
    assert_eq!(
        during_title, "Loading — empty.txt",
        "same-file empty refresh loading must show the active loading notice in the frame caption, got {during_title}"
    );
    assert_eq!(
        during_document, before_document,
        "same-file empty refresh loading must keep the ready empty document, during={during_document:?} before={before_document:?}"
    );
    let loaded = {
        let session = session.lock().expect("session for held hydrate adopt");
        live_adopt_from_held_hydrate(&session, &held)
    };
    assert_eq!(
        loaded.active_file_identity, initial.active_file_identity,
        "hydrated empty refresh must keep ready identity"
    );
    assert!(
        !loaded.loading,
        "hydrated empty refresh must restore a ready presentation, loading={}",
        loaded.loading
    );
    assert_eq!(loaded.files[loaded.selected].old.text(), "");
    assert_eq!(loaded.files[loaded.selected].new.text(), "");
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loaded);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for held refresh hydrate");
    let hydrated_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (after_document, after_title) = loop {
        let document = soda_native_test_support::document_text_for_pid(pid);
        let title = soda_native_test_support::frame_title_for_pid(pid);
        let caption_ready = title.as_deref() == Ok("sd vdiff");
        let body_ready = document.as_deref() == Ok("");
        let timed_out = Instant::now() >= hydrated_deadline;
        if (caption_ready && body_ready) || timed_out {
            if !body_ready || !caption_ready {
                println!(
                    "empty-after-hydrate document={document:?} title={title:?} caption_ready={caption_ready} timed_out={timed_out}"
                );
            }
            break (
                document.expect("empty document must stay published after hydrate"),
                title.expect("restored caption must publish"),
            );
        }
        thread::yield_now();
    };
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("empty refresh STA must exit Ok after WM_CLOSE");
    assert_eq!(
        after_title, "sd vdiff",
        "released same-file empty refresh hydrate must restore the normal frame caption, got {after_title}"
    );
    assert_eq!(
        after_document, before_document,
        "released same-file empty refresh hydrate must keep the ready empty document, after={after_document:?} before={before_document:?}"
    );
}

#[test]
fn live_sta_unhydrated_same_key_refresh_shows_loading_notice() {
    let fixture = live_named_opened_repo("visible.txt", "confirmed-old\n", "confirmed-new\n");
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session for unhydrated same-key refresh");
    let snapshot = session.snapshot();
    let (path, cl) = snapshot
        .selected
        .clone()
        .expect("unhydrated fixture must have an actor-selected file");
    let selected_generation = snapshot
        .generation
        .checked_add(1)
        .expect("select_generation for unhydrated selected file");
    session
        .select_generation(&path, Some(&cl), selected_generation)
        .expect("select same-key generation without publishing hydrate");
    assert!(
        session
            .hydrate_selected(snapshot.generation)
            .expect("old-generation hydrate probe")
            .is_none(),
        "select_generation must leave the prior generation unhydrated"
    );
    let initial = live_unhydrated_selected_adopt(&session);
    assert_eq!(
        initial
            .active_file_identity
            .as_ref()
            .map(|(path, cl)| (path.as_str(), cl.as_str())),
        Some(("visible.txt", "default")),
        "unhydrated selected adopt must carry actor path+CL, got {:?}",
        initial.active_file_identity
    );
    assert!(
        !initial.loading,
        "unhydrated selected presentation is not typed loading, loading={}",
        initial.loading
    );
    assert!(
        initial.files[initial.selected]
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("Source unavailable — visible.txt")),
        "production unhydrated conversion must be the source-unavailable stub, got {:?}",
        initial.files[initial.selected].notice
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process unhydrated refresh reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_runtime(&initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-unhydrated".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-unhydrated"),
                live,
            );
            finish_sta_result("soda-native-live-unhydrated", done_tx, result);
        })
        .expect("spawn in-process live STA");
    let session = Arc::new(Mutex::new(session));
    let ack_session = session.clone();
    thread::Builder::new()
        .name("soda-native-live-unhydrated-ack".to_owned())
        .spawn(move || {
            while let Ok(command) = command_rx.recv() {
                if let soda_windows_ui::LiveCommand::AcknowledgeNavigation {
                    command_id,
                    applied,
                    error,
                } = command
                {
                    ack_session
                        .lock()
                        .expect("ack session")
                        .acknowledge_visible_navigation(&command_id, applied, error)
                        .expect("persist unhydrated refresh navigation ack");
                }
            }
        })
        .expect("spawn navigation ack forwarder");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(initial.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for unhydrated selected adopt");
    let unhydrated =
        soda_native_test_support::wait_document_contains(pid, "Source unavailable — visible.txt")
            .expect("unhydrated selected presentation must publish the production stub");
    assert!(
        unhydrated.contains("Source unavailable — visible.txt"),
        "selected-but-not-hydrated same-key window must show the unhydrated stub, got {unhydrated}"
    );
    let loading_generation = selected_generation
        .checked_add(1)
        .expect("refresh loading generation");
    let held = {
        let mut session = session.lock().expect("session for held hydrate");
        session
            .select_generation(&path, Some(&cl), loading_generation)
            .expect("same-key select_generation for held hydrate");
        session
            .hydrate_selected(loading_generation)
            .expect("actor hydrate_selected for unhydrated refresh")
            .expect("actor hydrate must return the selected fixture")
    };
    assert!(
        held.get("path")
            .and_then(|value| value.as_str())
            .is_some_and(|path| path == "visible.txt"),
        "held actor hydrate must stay on visible.txt, got {held}"
    );
    let loading = initial
        .clone()
        .with_refresh_loading(initial.selected, loading_generation)
        .expect("production refresh loading adopt");
    assert!(
        loading.loading,
        "production refresh loading must set typed loading"
    );
    assert_eq!(
        loading.files[initial.selected].notice.as_deref(),
        Some("Loading — visible.txt")
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading.clone());
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for production refresh loading");
    let loading_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let (loading_document, loading_title, loading_visible, sta_during_loading) = loop {
        let document = soda_native_test_support::document_text_for_pid(pid).ok();
        let title = soda_native_test_support::frame_title_for_pid(pid).ok();
        let visible = soda_native_test_support::visible_text_for_pid(pid).ok();
        let sta = done_rx.try_recv();
        if document
            .as_deref()
            .is_some_and(|text| text.contains("Loading — visible.txt"))
            || !matches!(sta, Err(mpsc::TryRecvError::Empty))
            || Instant::now() >= loading_deadline
        {
            break (document, title, visible, sta);
        }
        thread::yield_now();
    };
    println!(
        "unhydrated-refresh-loading identity={:?} loading_gen={} held_path={:?} title={:?} document={loading_document:?} visible={loading_visible:?} sta={sta_during_loading:?}",
        loading.active_file_identity,
        loading.generation,
        held.get("path"),
        loading_title
    );
    assert!(
        matches!(sta_during_loading, Err(mpsc::TryRecvError::Empty)),
        "production refresh loading must keep the owned window, STA already exited {sta_during_loading:?}; document={loading_document:?}; title={loading_title:?}; visible={loading_visible:?}"
    );
    assert!(
        loading_document
            .as_deref()
            .is_some_and(|text| text.contains("Loading — visible.txt")),
        "unconfirmed same-key refresh loading must present the Loading notice, got {loading_document:?}; title={loading_title:?}; visible={loading_visible:?}; identity={:?}",
        loading.active_file_identity
    );
    assert!(
        loading_title
            .as_deref()
            .is_some_and(|title| title.contains("Loading — visible.txt")),
        "unconfirmed same-key refresh loading must show the active loading notice in the frame caption, got {loading_title:?}"
    );
    let loaded = {
        let session = session.lock().expect("session for held hydrate adopt");
        live_adopt_from_held_hydrate(&session, &held)
    };
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loaded);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for held refresh hydrate");
    let hydrated = soda_native_test_support::wait_document_contains(pid, "confirmed-old")
        .expect("released hydrate must publish the confirmed source");
    live_frame.close().expect("close in-process live frame");
    let ui_result = wait_in_process_sta(&done_rx, Instant::now() + NATIVE_LIVE_TIMEOUT)
        .expect("in-process live STA must exit after WM_CLOSE");
    live_frame.mark_already_ended();
    drop(live_frame);
    drop(desktop);
    ui_result.expect("unhydrated refresh STA must exit Ok after WM_CLOSE");
    assert!(
        hydrated.contains("confirmed-old"),
        "released unhydrated refresh hydrate must present the confirmed source, got {hydrated}"
    );
}

#[test]
fn public_live_close_finishes_owned_worker_and_preserves_peer_claim() {
    let fixture = live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned public close and peer reservation");
    let launch = || {
        let run = public_sd()
            .arg("vdiff")
            .current_dir(&fixture.0)
            .output()
            .expect("launch owned public live viewer");
        assert!(
            run.status.success(),
            "public launch failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let receipt: serde_json::Value =
            serde_json::from_slice(&run.stdout).expect("public live launch JSON");
        let pid = u32::try_from(
            receipt["data"][0]["viewerPid"]
                .as_u64()
                .expect("owned viewer PID"),
        )
        .expect("viewer PID fits the native process API");
        let viewer = OwnedViewer(pid);
        let process = soda_native_test_support::OwnedProcessQuery::open(pid)
            .expect("hold owned process identity through exit");
        let session = receipt["data"][0]["sessionId"]
            .as_str()
            .expect("owned live session")
            .to_owned();
        (viewer, process, session)
    };
    let review = |args: &[&str]| {
        soda_rs::review_command::run(
            &args
                .iter()
                .map(|value| (*value).to_owned())
                .collect::<Vec<_>>(),
            &fixture.0,
        )
        .expect("agent operation on owned live session")
    };
    let claim = |session: &str, body: &str| {
        let note = review(&["note", session, "-m", body]);
        assert_eq!(note["openTaskCount"], 1);
        let thread = note["task"]["threadId"]
            .as_str()
            .expect("owned note thread")
            .to_owned();
        let claimed = review(&["claim", &thread, "-s", session, "-a", "marcusm"]);
        assert_eq!(claimed["task"]["queue"], "claimed");
        assert_eq!(claimed["task"]["claimedBy"], "marcusm");
        thread
    };
    let close = |viewer: OwnedViewer, process: &soda_native_test_support::OwnedProcessQuery| {
        let started = Instant::now();
        let deadline = started + NATIVE_LIVE_TIMEOUT;
        soda_native_test_support::close_review_frame(viewer.0)
            .expect("post close to owned public frame");
        loop {
            let (running, exit) = process.exit_code().expect("query held owned process");
            if !running {
                // Confirmed termination must not leave later PID-only cleanup armed.
                std::mem::forget(viewer);
                assert_eq!(
                    exit, 0,
                    "owned UI and source worker must finish successfully"
                );
                eprintln!(
                    "owned-public-close:pid={}:elapsed_ms={}",
                    process.pid,
                    started.elapsed().as_millis()
                );
                break;
            }
            assert!(
                Instant::now() < deadline,
                "owned public viewer did not finish after WM_CLOSE"
            );
            std::thread::yield_now();
        }
    };

    let (first, first_process, first_session) = launch();
    let (peer, peer_process, peer_session) = launch();
    assert_ne!(first_session, peer_session);
    claim(&first_session, "first owned close task");
    let peer_body = "peer owned close task";
    let peer_thread = claim(&peer_session, peer_body);
    close(first, &first_process);

    let closed =
        soda_rs::review_command::run(&["show".to_owned(), first_session.clone()], &fixture.0)
            .expect_err("closed session must return the standard agent refusal");
    assert!(
        matches!(
            closed,
            soda_rs::review_command::ReviewCommandError::Invalid(ref message)
                if message == &format!("review session not found: {first_session}")
        ),
        "closed-session refusal must name its exact session: {closed:?}"
    );
    let inbox = review(&["inbox", &peer_session, "-t", "claimed"]);
    assert_eq!(inbox["sessionId"], peer_session);
    assert_eq!(inbox["openTaskCount"], 1);
    let tasks = inbox["tasks"]
        .as_array()
        .expect("peer claimed task inventory");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["threadId"], peer_thread);
    assert_eq!(tasks[0]["claimedBy"], "marcusm");
    assert_eq!(tasks[0]["body"], peer_body);
    let text = soda_native_test_support::wait_document_contains(peer.0, "after")
        .expect("peer source remains available through native");
    assert!(
        text.contains("after"),
        "peer must retain its fixture source"
    );
    close(peer, &peer_process);
}

fn history_source_live_repo() -> (Fixture, String) {
    let root = std::env::temp_dir().join(format!("soda-native-live-history-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create history live fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("tracked.txt"), "history-one\n").expect("write first history content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("add first history file");
    index.write().expect("persist first index");
    let first_tree = repository
        .find_tree(index.write_tree().expect("write first tree"))
        .expect("read first tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    let first = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-one",
            &first_tree,
            &[],
        )
        .expect("commit first history");
    fs::write(root.join("tracked.txt"), "history-two\n").expect("write head history content");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("add head history file");
    index.write().expect("persist head index");
    let head_tree = repository
        .find_tree(index.write_tree().expect("write head tree"))
        .expect("read head tree");
    let first_commit = repository.find_commit(first).expect("read first commit");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-two",
            &head_tree,
            &[&first_commit],
        )
        .expect("commit head history");
    let have_rev = head_tree
        .get_path(Path::new("tracked.txt"))
        .expect("read head blob")
        .id()
        .to_string();
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join("tracked.txt"), "history-worktree\n").expect("write worktree change");
    let worktree = fixture_worktree(&root);
    open_pending_path(&root, &worktree, "tracked.txt", have_rev);
    (Fixture(root), first.to_string())
}

fn live_source_runtime(
    session: &soda_rs::review_native_session::NativeReviewSession,
    adopt: &soda_ui_contract::ViewerAdopt,
    commands: mpsc::Sender<soda_windows_ui::SourceLiveCommand>,
    pending: Arc<Mutex<VecDeque<soda_windows_ui::SourceViewerAdopt>>>,
) -> soda_windows_ui::SourceRuntime {
    let snapshot = session.snapshot();
    soda_windows_ui::SourceRuntime {
        generation: adopt.generation,
        commands,
        pending,
        active_file_identity: adopt.active_file_identity.clone(),
        file_identities: adopt.file_identities.clone(),
        sources: snapshot
            .sources
            .iter()
            .map(|source| (source.id.clone(), source.label.clone()))
            .collect(),
        source_identity: live_test_source_identity(&snapshot.source_identity),
        bound_oid: snapshot.bound_history_oid.clone(),
        binding_revision: snapshot.binding_revision,
        inventory_revision: snapshot.inventory_revision,
    }
}

fn live_test_source_identity(
    identity: &soda_rs::review_native_session::SourceIdentity,
) -> soda_windows_ui::SourceIdentity {
    match identity {
        soda_rs::review_native_session::SourceIdentity::WorkingSet => {
            soda_windows_ui::SourceIdentity::WorkingSet
        }
        soda_rs::review_native_session::SourceIdentity::History { oid } => {
            soda_windows_ui::SourceIdentity::History { oid: oid.clone() }
        }
        soda_rs::review_native_session::SourceIdentity::Unspecified => {
            soda_windows_ui::SourceIdentity::Unspecified
        }
    }
}

fn live_source_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> soda_windows_ui::SourceViewerAdopt {
    let snapshot = session.snapshot();
    soda_windows_ui::SourceViewerAdopt {
        actions_enabled: session.supports_actions(),
        navigation_row: session.pending_navigation_row(),
        adopt: live_test_adopt(session),
        merge_files: session.merge_file_actions(),
        sources: snapshot
            .sources
            .iter()
            .map(|source| (source.id.clone(), source.label.clone()))
            .collect(),
        source_identity: live_test_source_identity(&snapshot.source_identity),
        bound_oid: snapshot.bound_history_oid.clone(),
        pending_oid: snapshot.pending_history_oid.clone(),
        binding_revision: snapshot.binding_revision,
        inventory_revision: snapshot.inventory_revision,
    }
}

#[test]
fn live_sta_bare_launch_defers_history_combo_and_binds_advertised_oid() {
    let (fixture, first) = history_source_live_repo();
    let mut session =
        soda_rs::review_native_session::NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open bare live working-set session");
    let snapshot = session.snapshot();
    assert!(
        snapshot.history_selector,
        "bare live launch must expose the history selector"
    );
    assert!(
        snapshot.sources.is_empty(),
        "bare live launch must defer the history catalogue"
    );
    let initial = live_test_adopt(&session);
    assert!(
        initial
            .files
            .get(initial.selected)
            .is_some_and(|file| file.new.text().contains("history-worktree")),
        "initial HistoryWorkingSet must show the worktree body"
    );
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process STA barrier reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_source_runtime(&session, &initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-history-combo".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-history-combo"),
                live,
            );
            finish_sta_result("soda-native-live-history-combo", done_tx, result);
        })
        .expect("spawn in-process history STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    let shown = soda_native_test_support::wait_document_contains(pid, "history-worktree")
        .expect("initial in-process native worktree");
    assert!(
        shown.contains("history-worktree"),
        "STA host must first show the working-set body, got {shown}"
    );
    assert!(
        session
            .refresh_history_catalogue()
            .expect("refresh deferred history catalogue"),
        "deferred history catalogue must change after initial presentation"
    );
    {
        let mut queue = pending.lock().expect("pending source adopt queue");
        queue.push_back(live_source_adopt(&session));
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for deferred history catalogue");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let labels = loop {
        let labels = soda_native_test_support::history_combo_labels_for_pid(pid)
            .expect("read deferred history ComboBox labels");
        if labels.iter().any(|label| label.starts_with(&first[..8])) {
            break labels;
        }
        assert!(
            Instant::now() < deadline,
            "deferred history ComboBox did not advertise {first}, got {labels:?}"
        );
        thread::yield_now();
    };
    assert_eq!(
        labels.first().map(String::as_str),
        Some("Working set"),
        "catalogue adoption must retain the working-set entry first"
    );
    assert_eq!(
        soda_native_test_support::current_history_source_label_for_pid(pid)
            .expect("read selected source after deferred catalogue"),
        "Working set",
        "catalogue adoption must retain working-set selection"
    );
    assert_eq!(
        soda_native_test_support::history_source_center_delta_for_pid(pid)
            .expect("measure deferred history source alignment"),
        0,
        "deferred history must preserve exact source-row alignment"
    );
    match command_rx.try_recv() {
        Ok(command) => panic!("programmatic combo fill must not submit {command:?}"),
        Err(mpsc::TryRecvError::Empty) => {}
        Err(mpsc::TryRecvError::Disconnected) => {
            panic!("history command channel closed before selector use")
        }
    }
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select advertised history oid in ComboBox");
    let submitted = {
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            match command_rx.try_recv() {
                Ok(soda_windows_ui::SourceLiveCommand::RequestHistory { oid, .. }) => break oid,
                Ok(other) => panic!("history ComboBox must submit RequestHistory, got {other:?}"),
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "history ComboBox did not submit RequestHistory"
                    );
                    thread::yield_now();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("history command channel closed during selector")
                }
            }
        }
    };
    assert_eq!(
        submitted, first,
        "selector must request the advertised full oid"
    );
    session
        .select_history_source(&submitted)
        .expect("bind advertised history oid");
    {
        let mut queue = pending.lock().expect("pending source adopt queue");
        queue.push_back(live_source_adopt(&session));
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for history adopt");
    let bound = soda_native_test_support::wait_document_contains(pid, "history-one")
        .expect("native after history ComboBox bind");
    assert!(
        bound.contains("history-one") && !bound.contains("history-worktree"),
        "bound history source must present history-one, got {bound}"
    );
    fs::write(fixture.0.join("tracked.txt"), "history-mutated\n")
        .expect("rewrite worktree after history bind");
    session.refresh().expect("refresh bound history source");
    {
        let mut queue = pending.lock().expect("pending source adopt queue");
        queue.push_back(live_source_adopt(&session));
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for pinned refresh");
    let refreshed = soda_native_test_support::wait_document_contains(pid, "history-one")
        .expect("native after pinned history refresh");
    assert!(
        refreshed.contains("history-one") && !refreshed.contains("history-mutated"),
        "refresh must keep the bound history body, got {refreshed}"
    );
    live_frame.close().expect("close history combo frame");
    let sta = live_frame.wait_ended();
    live_frame.mark_already_ended();
    assert_eq!(sta, Some(Ok(())), "history combo STA must exit cleanly");
}

#[test]
fn live_sta_history_keeps_committed_a_when_queued_b_fails() {
    let (fixture, first) = history_source_live_repo();
    let mut session = soda_rs::review_native_session::NativeReviewSession::open_live(
        &fixture.0,
        &["...".to_owned()],
    )
    .expect("open live history working-set session");
    let initial = live_test_adopt(&session);
    let desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("owned in-process STA A-then-B reservation");
    let (commands, command_rx) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let (ready_tx, ready_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let live = live_source_runtime(&session, &initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-history-keep-a".to_owned())
        .spawn(move || {
            let result = soda_windows_ui::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows_ui::current_ui_thread())
                        .map_err(|error| error.to_string())?;
                    Ok(())
                },
                sta_diagnostic_callback("soda-native-live-history-keep-a"),
                live,
            );
            finish_sta_result("soda-native-live-history-keep-a", done_tx, result);
        })
        .expect("spawn in-process history keep-A STA");
    let ui_thread = wait_live_ready(&ready_rx, &done_rx);
    let pid = std::process::id();
    let mut live_frame = InProcessLiveFrame::new(pid, &desktop, &done_rx);
    soda_native_test_support::wait_document_contains(pid, "history-worktree")
        .expect("initial in-process native worktree");
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select committed source A");
    let submitted = {
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            match command_rx.try_recv() {
                Ok(soda_windows_ui::SourceLiveCommand::RequestHistory { oid, .. }) => break oid,
                Ok(other) => panic!("history ComboBox must submit RequestHistory, got {other:?}"),
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(
                        Instant::now() < deadline,
                        "history ComboBox did not submit RequestHistory for A"
                    );
                    thread::yield_now();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    panic!("history command channel closed during A selector")
                }
            }
        }
    };
    assert_eq!(submitted, first);
    session
        .select_history_source(&submitted)
        .expect("commit source A");
    {
        let mut queue = pending.lock().expect("pending source adopt queue");
        queue.push_back(live_source_adopt(&session));
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for A adopt");
    assert_eq!(wait_pane_text(pid, HISTORY_ONE_PANE), HISTORY_ONE_PANE);
    session
        .request_history_source("not-an-advertised-oid")
        .expect_err("queued B replacement must fail validation");
    let mut failed = live_source_adopt(&session);
    failed.adopt.error = Some(
        "soda: native vdiff has no advertised history source 'not-an-advertised-oid'.".to_owned(),
    );
    {
        let mut queue = pending.lock().expect("pending source adopt queue");
        queue.push_back(failed);
    }
    soda_windows_ui::wake_ui_thread(ui_thread).expect("wake STA for failed B adopt");
    assert_eq!(wait_pane_text(pid, HISTORY_ONE_PANE), HISTORY_ONE_PANE);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(first.as_str()));
    live_frame.close().expect("close history keep-A frame");
    let sta = live_frame.wait_ended();
    live_frame.mark_already_ended();
    assert_eq!(sta, Some(Ok(())), "history keep-A STA must exit cleanly");
}

fn history_empty_catalogue_live_repo() -> Fixture {
    let root = std::env::temp_dir().join(format!(
        "soda-native-live-history-unborn-{}",
        Uuid::new_v4()
    ));
    fs::create_dir_all(&root).expect("create empty-catalogue live fixture");
    Repository::init(&root).expect("initialize unborn git repository");
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    Fixture(root)
}

#[test]
fn public_live_history_ellipsis_empty_catalogue_shows_working_set_selector() {
    let fixture = history_empty_catalogue_live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("public history empty-catalogue reservation");
    let run = public_sd()
        .arg("vdiff")
        .arg("...")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public live history empty catalogue");
    assert!(
        run.status.success(),
        "public live history empty catalogue failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("public history empty-catalogue launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = receipt["data"][0]["sessionId"]
        .as_str()
        .expect("empty-catalogue history must bind a review session")
        .to_owned();
    let labels = soda_native_test_support::history_combo_labels_for_pid(pid)
        .expect("ellipsis empty catalogue must expose the History source ComboBox");
    drop(viewer);
    assert!(
        session_id.starts_with("native-vdiff-"),
        "live session id: {session_id}"
    );
    assert!(
        labels.iter().any(|label| label == "Working set"),
        "empty catalogue selector must include Working set, got {labels:?}"
    );
}

#[test]
fn public_live_history_ellipsis_combo_binds_inventory_and_pins_refresh() {
    let (fixture, first) = history_source_live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("public history picker reservation");
    let run = public_sd()
        .arg("vdiff")
        .arg("...")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public live history vdiff");
    assert!(
        run.status.success(),
        "public live history vdiff failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("public history live launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = details["sessionId"]
        .as_str()
        .expect("history live viewer must bind a review session")
        .to_owned();
    assert_eq!(details["window"], "native");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound history session is visible to the agent inventory");
    assert_eq!(
        bound.runtime.as_ref().map(|runtime| runtime.kind.clone()),
        Some(ReviewRuntimeKind::NativeViewer)
    );
    let labels = soda_native_test_support::history_combo_labels_for_pid(pid)
        .expect("public CLI history ComboBox");
    assert!(
        labels.iter().any(|label| label == "Working set"),
        "public CLI selector must include Working set, got {labels:?}"
    );
    assert!(
        labels.iter().any(|label| label.contains(&first[..8])),
        "public CLI selector must advertise the first oid, got {labels:?}"
    );
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select advertised history oid through public CLI ComboBox");
    let bound_text = soda_native_test_support::wait_document_contains(pid, "history-one")
        .expect("native after public CLI history bind");
    assert!(
        bound_text.contains("history-one") && !bound_text.contains("history-worktree"),
        "public CLI bind must present history-one, got {bound_text}"
    );
    let structure_path = bound.dir.join("structure.json");
    let before_structure =
        fs::read(&structure_path).expect("read history session structure before refresh");
    fs::write(fixture.0.join("tracked.txt"), "history-mutated\n")
        .expect("rewrite worktree after public CLI history bind");
    soda_native_test_support::refresh_source_for_pid(pid).expect("refresh pinned history with F5");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        if fs::read(&structure_path)
            .ok()
            .is_some_and(|bytes| bytes != before_structure)
        {
            break;
        }
        let text = soda_native_test_support::document_text_for_pid(pid).unwrap_or_default();
        if text.contains("history-mutated") {
            panic!("public CLI refresh must keep the bound history body, got {text}");
        }
        assert!(
            Instant::now() < deadline,
            "public CLI bound history refresh did not rewrite session structure"
        );
        thread::yield_now();
    }
    let refreshed = soda_native_test_support::wait_document_contains(pid, "history-one")
        .expect("native after public CLI pinned history refresh");
    drop(viewer);
    assert!(
        refreshed.contains("history-one") && !refreshed.contains("history-mutated"),
        "public CLI refresh must keep the bound history body, got {refreshed}"
    );
}

fn history_empty_commit_live_repo() -> (Fixture, String, String) {
    let root = std::env::temp_dir().join(format!(
        "soda-native-live-history-empty-commit-{}",
        Uuid::new_v4()
    ));
    fs::create_dir_all(&root).expect("create empty-commit live fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("tracked.txt"), "history-one\n").expect("write first history content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("add first history file");
    index.write().expect("persist first index");
    let tree = repository
        .find_tree(index.write_tree().expect("write first tree"))
        .expect("read first tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    let first = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-one",
            &tree,
            &[],
        )
        .expect("commit first history");
    let first_commit = repository.find_commit(first).expect("read first commit");
    let empty = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-empty",
            &tree,
            &[&first_commit],
        )
        .expect("commit empty history");
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    (Fixture(root), first.to_string(), empty.to_string())
}

fn wait_structure_bound_oid(session_dir: &Path, oid: &str) -> serde_json::Value {
    let path = session_dir.join("structure.json");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if value["files"]
                    .as_array()
                    .is_some_and(|files| files.iter().any(|file| file["cl"].as_str() == Some(oid)))
                {
                    return value;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "structure.json did not bind oid {oid} at {}",
            path.display()
        );
        thread::yield_now();
    }
}

fn wait_structure_file_count(session_dir: &Path, count: usize) -> serde_json::Value {
    let path = session_dir.join("structure.json");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if value["files"]
                    .as_array()
                    .is_some_and(|files| files.len() == count)
                {
                    return value;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "structure.json did not reach {count} files at {}",
            path.display()
        );
        thread::yield_now();
    }
}

fn wait_tree_count(pid: u32, count: usize) {
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        if soda_native_test_support::tree_item_count(pid).ok() == Some(count) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "owned tree did not reach {count} rows pid={pid}"
        );
        thread::yield_now();
    }
}

fn wait_pane_text(pid: u32, expected: &str) -> String {
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    let mut last = String::new();
    loop {
        if let Ok(text) = soda_native_test_support::document_text_for_pid(pid) {
            if text == expected {
                return text;
            }
            last = text;
        }
        assert!(
            Instant::now() < deadline,
            "pane text was not {expected:?}, last={last:?} pid={pid}"
        );
        thread::yield_now();
    }
}

const HISTORY_ONE_PANE: &str = "1 + history-one";

#[test]
fn public_live_history_ellipsis_empty_commit_has_zero_inventory_rows() {
    let (fixture, first, empty) = history_empty_commit_live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("public empty-commit history reservation");
    let run = public_sd()
        .arg("vdiff")
        .arg("...")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public live empty-commit history");
    assert!(
        run.status.success(),
        "public live empty-commit history failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("public empty-commit launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = receipt["data"][0]["sessionId"]
        .as_str()
        .expect("empty-commit history must bind a review session")
        .to_owned();
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound empty-commit session is visible to the agent inventory");
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select first advertised history oid");
    let first_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    assert_eq!(first_text, HISTORY_ONE_PANE);
    // Repository root, history source group, and one file.
    wait_tree_count(pid, 3);
    wait_structure_bound_oid(&bound.dir, &first);
    soda_native_test_support::select_history_source_for_pid(pid, &empty[..8])
        .expect("select advertised empty history commit");
    let structure = wait_structure_file_count(&bound.dir, 0);
    wait_tree_count(pid, 0);
    let text = wait_pane_text(pid, "No changed files");
    let label = soda_native_test_support::current_history_source_label_for_pid(pid)
        .expect("empty-commit ComboBox label");
    drop(viewer);
    assert!(
        label.contains(&empty[..8]),
        "empty commit must pin the empty oid in the selector, got {label}"
    );
    assert!(
        structure["files"]
            .as_array()
            .is_some_and(|files| files.is_empty()),
        "empty commit inventory must have zero structure rows, got {structure}"
    );
    assert_eq!(text, "No changed files");
}

#[test]
fn public_live_history_keeps_committed_a_when_queued_b_fails() {
    let (fixture, first) = history_source_live_repo();
    let head = Repository::open(&fixture.0)
        .expect("open history fixture")
        .head()
        .expect("read HEAD")
        .peel_to_commit()
        .expect("peel HEAD")
        .id()
        .to_string();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve()
        .expect("public A-then-B-fail reservation");
    let run = public_sd()
        .arg("vdiff")
        .arg("...")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public live history for A-then-B");
    assert!(
        run.status.success(),
        "public live A-then-B history failed: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("public A-then-B launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native live process receipt") as u32;
    let viewer = OwnedViewer(pid);
    let session_id = receipt["data"][0]["sessionId"]
        .as_str()
        .expect("A-then-B history must bind a review session")
        .to_owned();
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list live sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound A-then-B session is visible to the agent inventory");
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select committed source A");
    let bound_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    assert_eq!(bound_text, HISTORY_ONE_PANE);
    let source_a = wait_structure_bound_oid(&bound.dir, &first);
    let populated_tree_rows = 3; // Repository root, history source group, and one file.
    wait_tree_count(pid, populated_tree_rows);
    Repository::open(&fixture.0)
        .expect("open history fixture")
        .set_head_detached(Oid::from_str(&first).expect("parse committed A"))
        .expect("repoint HEAD so advertised B fails validation");
    soda_native_test_support::select_history_source_for_pid(pid, &head[..8])
        .expect("queue previously advertised B after A committed");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let structure = fs::read(bound.dir.join("structure.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let text = soda_native_test_support::document_text_for_pid(pid).unwrap_or_default();
        let tree = soda_native_test_support::tree_item_count(pid).unwrap_or(0);
        let label =
            soda_native_test_support::current_history_source_label_for_pid(pid).unwrap_or_default();
        let oid = structure.as_ref().and_then(|value| {
            value["files"]
                .as_array()
                .and_then(|files| files.first())
                .and_then(|file| file["cl"].as_str())
                .map(str::to_owned)
        });
        if oid.as_deref() == Some(head.as_str()) || text == "1 + history-two" {
            panic!(
                "queued B failure must keep committed A; oid={oid:?}; tree={tree}; label={label}; text={text}"
            );
        }
        if label.contains(&first[..8])
            && oid.as_deref() == Some(first.as_str())
            && text == HISTORY_ONE_PANE
            && tree == populated_tree_rows
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queued B failure did not snap ComboBox back to committed A; oid={oid:?}; tree={tree}; label={label}; text={text}"
        );
        thread::yield_now();
    }
    let kept = wait_structure_bound_oid(&bound.dir, &first);
    let structure = wait_structure_file_count(&bound.dir, 1);
    let kept_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    drop(viewer);
    assert_eq!(source_a["files"][0]["cl"].as_str(), Some(first.as_str()));
    assert_eq!(kept["files"][0]["cl"].as_str(), Some(first.as_str()));
    assert_eq!(
        structure["files"][0]["cl"].as_str(),
        Some(first.as_str()),
        "agent structure must keep committed A, got {structure}"
    );
    assert_eq!(kept_text, HISTORY_ONE_PANE);
}

#[test]
fn public_dpk_review_shows_exact_offline_source_in_both_views() {
    use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};

    let fixture =
        Fixture(std::env::temp_dir().join(format!("soda-native-dpk-workflow-{}", Uuid::new_v4())));
    fs::create_dir(&fixture.0).expect("offline DPK workflow directory");
    let archive = fixture.0.join("offline.dpk");
    dpk::write_archive(
        &archive,
        &DpkManifest::new(
            "soda",
            "review",
            "offline",
            1,
            vec!["offline source proof".to_owned()],
            vec![DpkRecord::new(
                1,
                DpkAction::Edit,
                DpkFileType::Text,
                "//depot/offline.txt",
                1,
                "offline.txt",
                Some(b"shared\r\nDPK-OLD-SOURCE\r\n".to_vec()),
                Some(b"shared\r\nDPK-NEW-SOURCE\r\n".to_vec()),
                None,
            )],
        ),
    )
    .expect("independent offline old/new facets");
    let original = fs::read(&archive).expect("original archive bytes");
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned offline workflow");
    let run = public_sd()
        .args(["vdiff", "offline.dpk"])
        .current_dir(&fixture.0)
        .output()
        .expect("public positional DPK launch");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("offline launch receipt");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("owned DPK viewer") as u32;
    let viewer = OwnedViewer(pid);
    let unified = soda_native_test_support::document_text_for_pid(pid);
    let split = soda_native_test_support::send_split_command_for_pid(pid)
        .and_then(|()| soda_native_test_support::document_text_for_pid(pid));
    drop(viewer);
    assert_eq!(receipt["data"][0]["window"], "native");
    assert_eq!(
        unified.expect("offline unified source"),
        "1   shared\n2 - DPK-OLD-SOURCE\n2 + DPK-NEW-SOURCE"
    );
    assert_eq!(
        split.expect("offline split source"),
        "1   shared\n1   shared\n2 - DPK-OLD-SOURCE\n2 + DPK-NEW-SOURCE"
    );
    assert_eq!(fs::read(&archive).expect("archive after viewing"), original);
}

#[test]
fn public_native_working_file_exposes_assignment_action() {
    let fixture = live_repo();
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned action workflow");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch native working-set viewer");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("native launch receipt");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("owned viewer PID") as u32;
    let viewer = OwnedViewer(pid);
    let action = (|| -> Result<(), String> {
        soda_native_test_support::invoke_review_button_for_pid(pid, "Assign file")
            .map_err(|error| format!("open native assignment: {error}"))?;
        soda_native_test_support::set_review_action_input_for_pid(pid, "native-reviewed")
            .map_err(|error| format!("enter target changelist: {error}"))?;
        let log_path = receipt["data"][0]["logPath"]
            .as_str()
            .expect("owned diagnostic path");
        fs::write(fixture.0.join("tracked.txt"), "after\n")
            .map_err(|error| format!("refresh the same confirmed content: {error}"))?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Refresh")
            .map_err(|error| format!("request native working-set refresh: {error}"))?;
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|error| format!("owned draft did not refresh: {error}"))?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
            .map_err(|error| format!("apply native assignment: {error}"))?;
        let store = WorkspaceStore::new(
            WorkspacePaths::new(fixture.0.join(".sd")),
            fixture_worktree(&fixture.0),
        );
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        let mut confirmed_log_bytes = 0;
        loop {
            let state = store
                .read("2026-10-15T00:00:00.000Z")
                .map_err(|error| error.to_string())?;
            if state.changelists.get("native-reviewed").is_some_and(|cl| {
                cl.files
                    .iter()
                    .any(|file| file.workspace_path == "tracked.txt")
            }) {
                break;
            }
            let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
            let new_events = &log[confirmed_log_bytes..];
            if new_events.contains("native action source or file owner is stale.") {
                assert_eq!(
                    state.changelists["default"].files[0].workspace_path,
                    "tracked.txt"
                );
                assert_eq!(
                    fs::read(fixture.0.join("tracked.txt")).expect("refused file"),
                    b"after\n"
                );
                confirmed_log_bytes = log.len();
                // A new user confirmation is required after a safe stale-owner refusal.
                soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                    .map_err(|error| format!("confirm refreshed native target: {error}"))?;
            }
            if Instant::now() >= deadline {
                let log = fs::read_to_string(
                    receipt["data"][0]["logPath"]
                        .as_str()
                        .expect("owned diagnostic path"),
                )
                .expect("owned native action diagnostics");
                return Err(format!(
                    "native assignment did not reach workspace: {:?}; log={log}",
                    state.changelists
                ));
            }
            thread::yield_now();
        }
        let body = soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|error| error.to_string())?;
        assert!(body.contains("after"), "refreshed native body: {body}");
        assert_eq!(
            fs::read(fixture.0.join("tracked.txt")).expect("assigned file"),
            b"after\n"
        );
        Ok(())
    })();
    drop(viewer);
    let action = action.map_err(|error| {
        let log = fs::read_to_string(
            receipt["data"][0]["logPath"]
                .as_str()
                .expect("owned diagnostic path"),
        )
        .expect("owned native action diagnostics");
        format!("{error}; native diagnostics={log}")
    });
    action.expect("native working-file assignment reaches actual workspace ownership");
}

#[test]
fn public_native_file_revert_restores_the_confirmed_file() {
    let fixture = live_repo();
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned revert workflow");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch native revert viewer");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("revert launch receipt");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("owned revert PID") as u32;
    let viewer = OwnedViewer(pid);
    let log_path = receipt["data"][0]["logPath"]
        .as_str()
        .expect("owned revert diagnostics");
    let outcome = (|| -> Result<(), String> {
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|error| error.to_string())?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Revert file")
            .map_err(|error| error.to_string())?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        let mut confirmed_log_bytes = 0;
        loop {
            let bytes =
                fs::read(fixture.0.join("tracked.txt")).map_err(|error| error.to_string())?;
            let status = soda_native_test_support::review_action_status_for_pid(pid)
                .map_err(|error| error.to_string())?;
            let inventory = soda_native_test_support::tree_item_count(pid)
                .map_err(|error| error.to_string())?;
            if bytes == b"before\n" && status.contains("File revert applied.") && inventory == 0 {
                assert!(
                    status.contains("tracked.txt [default]"),
                    "exact reverted target: {status}"
                );
                return Ok(());
            }
            let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
            if log[confirmed_log_bytes..].contains("native action source or file owner is stale.") {
                assert_eq!(bytes, b"after\n", "safe refusal preserves working file");
                confirmed_log_bytes = log.len();
                soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                    .map_err(|error| error.to_string())?;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "native revert incomplete: status={status:?}; bytes={bytes:?}; log={log}"
                ));
            }
            thread::yield_now();
        }
    })();
    drop(viewer);
    outcome
        .expect("native confirmation must restore the actual selected file and refresh inventory");
}

#[test]
fn public_native_line_assignment_reports_invalid_line_and_assigns_exact_chunk() {
    let fixture = live_repo();
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned chunk workflow");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch native line viewer");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("chunk launch receipt");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("owned chunk PID") as u32;
    let viewer = OwnedViewer(pid);
    let log_path = receipt["data"][0]["logPath"]
        .as_str()
        .expect("chunk diagnostics");
    let store = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        fixture_worktree(&fixture.0),
    );
    let outcome = (|| -> Result<(), String> {
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|error| error.to_string())?;
        let open_line = |line: &str| -> Result<(), String> {
            let before = fs::read_to_string(log_path)
                .map_err(|error| error.to_string())?
                .len();
            soda_native_test_support::invoke_review_button_for_pid(pid, "Refresh")
                .map_err(|error| format!("request native line refresh: {error}"))?;
            let refresh_deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            loop {
                let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
                if log[before..].contains("stage=replace-presentation") {
                    break;
                }
                if Instant::now() >= refresh_deadline {
                    return Err(format!(
                        "native line refresh did not replace presentation: {log}"
                    ));
                }
                thread::yield_now();
            }
            soda_native_test_support::invoke_review_button_for_pid(pid, "Assign line")
                .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            loop {
                let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
                if log[before..].contains("Assign changed line in tracked.txt [default].") {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(format!("fresh owned line confirmation missing: {log}"));
                }
                thread::yield_now();
            }
            soda_native_test_support::set_review_action_input_for_pid(pid, "native-lines")
                .map_err(|error| error.to_string())?;
            soda_native_test_support::set_review_action_line_for_pid(pid, line)
                .map_err(|error| error.to_string())
        };
        soda_native_test_support::invoke_review_button_for_pid(pid, "Refresh")
            .map_err(|error| format!("request native line-assignment refresh: {error}"))?;
        open_line("2")?;
        let mut confirmed_log_bytes = fs::read_to_string(log_path)
            .map_err(|error| error.to_string())?
            .len();
        soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let status = soda_native_test_support::review_action_status_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if status.contains("no changed lines") {
                assert!(
                    status.contains("tracked.txt [default]"),
                    "failed line target: {status}"
                );
                let state = store
                    .read("2026-10-15T00:00:00.000Z")
                    .map_err(|error| error.to_string())?;
                let chunks = soda_rs::workspace_ops::chunks_for_file(
                    &state,
                    "//depot/tracked.txt",
                    b"before\n",
                    b"after\n",
                    "default",
                );
                assert_eq!(chunks[0].cl, "default");
                assert_eq!(
                    fs::read(fixture.0.join("tracked.txt")).expect("failed chunk file"),
                    b"after\n"
                );
                break;
            }
            let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
            let new_events = &log[confirmed_log_bytes..];
            if new_events.contains("source or file owner is stale")
                || new_events.contains("Action target changed.")
            {
                open_line("2")?;
                confirmed_log_bytes = fs::read_to_string(log_path)
                    .map_err(|error| error.to_string())?
                    .len();
                soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                    .map_err(|error| error.to_string())?;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "native invalid-line result missing: {status}; {log}"
                ));
            }
            thread::yield_now();
        }
        open_line("1")?;
        confirmed_log_bytes = fs::read_to_string(log_path)
            .map_err(|error| error.to_string())?
            .len();
        soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let state = store
                .read("2026-10-15T00:00:00.000Z")
                .map_err(|error| error.to_string())?;
            let chunks = soda_rs::workspace_ops::chunks_for_file(
                &state,
                "//depot/tracked.txt",
                b"before\n",
                b"after\n",
                "default",
            );
            let status = soda_native_test_support::review_action_status_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if chunks[0].cl == "native-lines"
                && status.contains("Chunk assignment at worktree line 1 to [native-lines] applied.")
            {
                assert_eq!(chunks.len(), 1);
                assert_eq!((chunks[0].worktree_start, chunks[0].worktree_lines), (1, 1));
                assert_eq!(
                    fs::read(fixture.0.join("tracked.txt")).expect("assigned chunk file"),
                    b"after\n"
                );
                let visible = soda_native_test_support::wait_document_contains(pid, "after")
                    .map_err(|error| error.to_string())?;
                assert!(visible.contains("after"));
                return Ok(());
            }
            let log = fs::read_to_string(log_path).map_err(|error| error.to_string())?;
            let new_events = &log[confirmed_log_bytes..];
            if new_events.contains("source or file owner is stale")
                || new_events.contains("Action target changed.")
            {
                open_line("1")?;
                confirmed_log_bytes = fs::read_to_string(log_path)
                    .map_err(|error| error.to_string())?
                    .len();
                soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                    .map_err(|error| error.to_string())?;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "native exact chunk assignment missing: {status}; chunks={chunks:?}; {log}"
                ));
            }
            thread::yield_now();
        }
    })();
    drop(viewer);
    let outcome = outcome.map_err(|error| {
        let log = fs::read_to_string(log_path).expect("owned native line diagnostics");
        format!("{error}; native diagnostics={log}")
    });
    outcome.expect(
        "native line action must report validation and change exact persistent chunk ownership",
    );
}

#[test]
fn public_native_changelist_actions_apply_exact_confirmed_membership() {
    for (command, applied, submit) in [
        (
            "Revert changelist",
            "Changelist [reviewed] revert applied.",
            false,
        ),
        (
            "Submit changelist",
            "Changelist [reviewed] submit applied.",
            true,
        ),
    ] {
        let fixture = live_two_file_repo();
        let store = WorkspaceStore::new(
            WorkspacePaths::new(fixture.0.join(".sd")),
            fixture_worktree(&fixture.0),
        );
        store
            .create_changelist("reviewed", "Native changelist actions", "owned fixture")
            .expect("reviewed CL description");
        store
            .assign_files(
                &["first.txt".to_owned(), "second.txt".to_owned()],
                "reviewed",
                "owned fixture",
            )
            .expect("reviewed membership");
        let repository = Repository::open(&fixture.0).expect("fixture repository config");
        let mut config = repository.config().expect("fixture config");
        config
            .set_str("user.name", "Review Test")
            .expect("fixture author");
        config
            .set_str("user.email", "review@example.invalid")
            .expect("fixture email");
        fs::write(fixture.0.join("third.txt"), "other-changelist\n").expect("other CL change");
        open_pending_path(
            &fixture.0,
            &fixture_worktree(&fixture.0),
            "third.txt",
            committed_blob(&fixture.0, "third.txt"),
        );
        store
            .assign_files(&["third.txt".to_owned()], "other", "owned fixture")
            .expect("other CL ownership");
        let before_head = Repository::open(&fixture.0)
            .expect("fixture repository")
            .head()
            .expect("fixture HEAD")
            .target()
            .expect("fixture HEAD id");
        let _desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("owned CL workflow");
        let run = public_sd()
            .arg("vdiff")
            .current_dir(&fixture.0)
            .output()
            .expect("launch native CL viewer");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stdout)
        );
        let receipt: serde_json::Value = serde_json::from_slice(&run.stdout).expect("CL receipt");
        let pid = receipt["data"][0]["viewerPid"].as_u64().expect("CL PID") as u32;
        let viewer = OwnedViewer(pid);
        let outcome = (|| -> Result<(), String> {
            soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_SOURCE)
                .map_err(|error| error.to_string())?;
            soda_native_test_support::invoke_review_button_for_pid(pid, command)
                .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            loop {
                let status = soda_native_test_support::review_action_status_for_pid(pid)
                    .map_err(|error| error.to_string())?;
                if status.contains("changelist [reviewed]") {
                    assert!(status.contains("Apply"), "explicit confirmation: {status}");
                    let (members, read_only) =
                        soda_native_test_support::review_action_input_for_pid(pid)
                            .map_err(|error| error.to_string())?;
                    assert_eq!(members, "first.txt; second.txt");
                    assert!(read_only, "confirmed membership must be read-only");
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(format!("CL confirmation unavailable: {status}"));
                }
                thread::yield_now();
            }
            soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                .map_err(|error| error.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            let mut confirmed_log_bytes = 0;
            loop {
                let status = soda_native_test_support::review_action_status_for_pid(pid)
                    .map_err(|error| error.to_string())?;
                if status.contains(applied) {
                    let repository = Repository::open(&fixture.0).expect("result repository");
                    let head = repository
                        .head()
                        .expect("result HEAD")
                        .peel_to_commit()
                        .expect("commit");
                    let tree = head.tree().expect("result tree");
                    for (file, changed, base) in [
                        ("first.txt", LIVE_FIRST_SOURCE, "before-first"),
                        ("second.txt", LIVE_SECOND_SOURCE, "before-second"),
                    ] {
                        let expected = format!("{}\n", if submit { changed } else { base });
                        assert_eq!(
                            fs::read(fixture.0.join(file)).expect("CL file"),
                            expected.as_bytes()
                        );
                        let blob = repository
                            .find_blob(tree.get_path(Path::new(file)).expect("committed file").id())
                            .expect("committed bytes");
                        assert_eq!(blob.content(), expected.as_bytes());
                    }
                    if submit {
                        assert_eq!(
                            head.parent_id(0).expect("new local commit parent"),
                            before_head
                        );
                    } else {
                        assert_eq!(head.id(), before_head);
                    }
                    assert_eq!(
                        fs::read(fixture.0.join("third.txt")).expect("other CL file"),
                        b"other-changelist\n"
                    );
                    let state = store
                        .read("2026-10-15T00:00:00.000Z")
                        .expect("result CL state");
                    assert_eq!(
                        state.changelists["other"].files[0].workspace_path,
                        "third.txt"
                    );
                    assert_eq!(state.changelists["default"].files.len(), 0);
                    soda_native_test_support::wait_document_contains(pid, "other-changelist")
                        .map_err(|error| error.to_string())?;
                    return Ok(());
                }
                let log =
                    fs::read_to_string(receipt["data"][0]["logPath"].as_str().expect("CL log"))
                        .map_err(|error| error.to_string())?;
                if log[confirmed_log_bytes..].contains("source or file owner is stale") {
                    assert_eq!(
                        fs::read(fixture.0.join("first.txt")).expect("refused first"),
                        format!("{LIVE_FIRST_SOURCE}\n").as_bytes()
                    );
                    confirmed_log_bytes = log.len();
                    soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                        .map_err(|error| error.to_string())?;
                }
                if Instant::now() >= deadline {
                    return Err(format!("CL action incomplete: {status}; {log}"));
                }
                thread::yield_now();
            }
        })();
        drop(viewer);
        outcome
            .expect("native CL action must mutate exact confirmed members and preserve other CL");
    }
}

struct NativeActionViewer(u32);

impl Drop for NativeActionViewer {
    fn drop(&mut self) {
        stop_owned_viewer(self.0);
    }
}

#[test]
fn public_native_merge_actions_use_selected_reference_and_canonical_chunk() {
    for (command, reference, expected) in [
        ("Resolve file", 0, "resolved\n"),
        ("Resolve chunk", 1, "incoming\n"),
    ] {
        let fixture = live_repo();
        let paths = WorkspacePaths::new(fixture.0.join(".sd"));
        let conflict_path = paths.conflicts_path(fixture_worktree(&fixture.0));
        fs::create_dir_all(conflict_path.parent().expect("conflict parent"))
            .expect("conflict directory");
        fs::write(&conflict_path, serde_json::json!({
            "version": 3, "conflicts": [{
                "path":"tracked.txt", "cls":["default"],
                "createdAt":"2026-10-15T00:00:00.000Z", "origin":"branch-divergence",
                "base":"YmVmb3JlCg==", "ours":"cmVzb2x2ZWQK", "theirs":"aW5jb21pbmcK",
                "baseMode":"100644", "oursMode":"100644", "theirsMode":"100644",
                "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
                "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
            }]
        }).to_string()).expect("canonical conflict");
        let chunk_id = soda_rs::conflicts::conflict_chunk_id(
            Some(b"before\n"),
            Some(b"resolved\n"),
            Some(b"incoming\n"),
        );
        let _desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("owned merge workflow");
        let run = public_sd()
            .arg("vdiff")
            .current_dir(&fixture.0)
            .output()
            .expect("native merge viewer");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stdout)
        );
        let receipt: serde_json::Value =
            serde_json::from_slice(&run.stdout).expect("merge receipt");
        let pid = receipt["data"][0]["viewerPid"].as_u64().expect("merge PID") as u32;
        let _viewer = NativeActionViewer(pid);
        let outcome = (|| -> Result<(), String> {
            soda_native_test_support::wait_document_contains(pid, "after")
                .map_err(|e| e.to_string())?;
            soda_native_test_support::invoke_review_button_for_pid(pid, command)
                .map_err(|e| e.to_string())?;
            soda_native_test_support::select_review_merge_target_for_pid(
                pid,
                reference,
                (command == "Resolve chunk").then_some(0),
            )
            .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            loop {
                let (preview, read_only) =
                    soda_native_test_support::review_merge_preview_for_pid(pid)
                        .map_err(|e| e.to_string())?;
                if preview.contains(expected.trim()) {
                    assert!(read_only, "merge preview is not an editor");
                    if command == "Resolve chunk" {
                        assert!(
                            preview.contains(&chunk_id),
                            "exact canonical chunk: {preview}"
                        );
                    }
                    break;
                }
                if Instant::now() >= deadline {
                    return Err(format!("exact merge preview missing: {preview}"));
                }
                thread::yield_now();
            }
            soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            let mut confirmed_log_bytes = 0;
            loop {
                let status = soda_native_test_support::review_action_status_for_pid(pid)
                    .map_err(|e| e.to_string())?;
                if fs::read(fixture.0.join("tracked.txt")).map_err(|e| e.to_string())?
                    == expected.as_bytes()
                    && status.contains("resolution applied.")
                {
                    assert!(
                        status.contains(if reference == 0 {
                            "refs/heads/main"
                        } else {
                            "refs/heads/topic"
                        }),
                        "{status}"
                    );
                    let conflicts = soda_rs::conflicts::read_carried_conflicts(&conflict_path)
                        .map_err(|e| e.to_string())?;
                    assert_eq!(conflicts.len(), 0, "actual completed conflict state");
                    soda_native_test_support::wait_document_contains(pid, expected.trim())
                        .map_err(|e| e.to_string())?;
                    return Ok(());
                }
                let log =
                    fs::read_to_string(receipt["data"][0]["logPath"].as_str().expect("merge log"))
                        .map_err(|e| e.to_string())?;
                if log[confirmed_log_bytes..].contains("source or file owner is stale") {
                    assert_eq!(
                        fs::read(fixture.0.join("tracked.txt")).expect("safe refusal bytes"),
                        b"after\n"
                    );
                    confirmed_log_bytes = log.len();
                    soda_native_test_support::invoke_review_button_for_pid(pid, "Apply action")
                        .map_err(|e| e.to_string())?;
                }
                if Instant::now() >= deadline {
                    return Err(format!("native merge not applied: {status}; {log}"));
                }
                thread::yield_now();
            }
        })();
        outcome.expect("native merge selection must resolve exact stored reference/chunk and refresh actual result");
    }
}

#[test]
fn public_native_merge_without_canonical_chunks_disables_chunk_resolution() {
    let fixture = live_repo();
    let path =
        WorkspacePaths::new(fixture.0.join(".sd")).conflicts_path(fixture_worktree(&fixture.0));
    fs::create_dir_all(path.parent().expect("conflict parent")).expect("conflict directory");
    fs::write(&path, serde_json::json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"createdAt":"2026-10-15T00:00:00.000Z","origin":"branch-divergence",
        "base":"YmVmb3JlCg==","ours":"YmVmb3JlCg==","theirs":"YmVmb3JlCg==",
        "baseMode":"100644","oursMode":"100644","theirsMode":"100644"
    }]}).to_string()).expect("carried file without conflict chunks");
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("owned availability workflow");
    let run = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("native merge viewer");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&run.stdout).expect("availability receipt");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("availability PID") as u32;
    let _viewer = NativeActionViewer(pid);
    let outcome = (|| -> Result<(), String> {
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        while !soda_native_test_support::review_button_enabled_for_pid(pid, "Resolve file")
            .map_err(|e| e.to_string())?
        {
            if Instant::now() >= deadline {
                return Err("whole-file resolution unavailable".to_owned());
            }
            thread::yield_now();
        }
        assert!(
            !soda_native_test_support::review_button_enabled_for_pid(pid, "Resolve chunk")
                .map_err(|e| e.to_string())?,
            "chunk control must be disabled when no canonical chunk is available"
        );
        assert!(
            !soda_native_test_support::review_button_enabled_for_pid(pid, "Assign file")
                .map_err(|e| e.to_string())?,
            "merge uses resolution actions"
        );
        assert_eq!(
            fs::read(fixture.0.join("tracked.txt")).expect("unchanged result"),
            b"after\n"
        );
        Ok(())
    })();
    outcome.expect("native chunk availability must reflect actual canonical chunks");
}

#[test]
fn public_native_dpk_and_commit_sources_keep_mutation_controls_disabled() {
    use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};

    for dpk_source in [true, false] {
        let fixture = live_repo();
        let archive = fixture.0.join("read-only.dpk");
        dpk::write_archive(
            &archive,
            &DpkManifest::new(
                "soda",
                "review",
                "offline",
                1,
                vec!["owned read-only source".to_owned()],
                vec![DpkRecord::new(
                    1,
                    DpkAction::Edit,
                    DpkFileType::Text,
                    "//depot/tracked.txt",
                    1,
                    "tracked.txt",
                    Some(b"offline-before\n".to_vec()),
                    Some(b"offline-after\n".to_vec()),
                    None,
                )],
            ),
        )
        .expect("offline source");
        let before = fs::read(&archive).expect("archive bytes");
        let _desktop =
            soda_native_test_support::ActiveDesktop::reserve().expect("owned read-only workflow");
        let mut command = public_sd();
        command.arg("vdiff");
        if dpk_source {
            command.arg("read-only.dpk");
        } else {
            command.args([
                "-c",
                &Repository::open(&fixture.0)
                    .expect("repo")
                    .head()
                    .expect("HEAD")
                    .target()
                    .expect("commit")
                    .to_string(),
            ]);
        }
        let run = command
            .current_dir(&fixture.0)
            .output()
            .expect("read-only native viewer");
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stdout)
        );
        let receipt: serde_json::Value =
            serde_json::from_slice(&run.stdout).expect("read-only receipt");
        let pid = receipt["data"][0]["viewerPid"]
            .as_u64()
            .expect("read-only PID") as u32;
        let _viewer = NativeActionViewer(pid);
        soda_native_test_support::wait_document_contains(
            pid,
            if dpk_source {
                "offline-after"
            } else {
                "before"
            },
        )
        .expect("read-only actual source");
        for action in [
            "Assign file",
            "Assign line",
            "Revert file",
            "Revert changelist",
            "Submit changelist",
            "Resolve file",
            "Resolve chunk",
        ] {
            assert!(
                !soda_native_test_support::review_button_enabled_for_pid(pid, action)
                    .expect("real native action control"),
                "{action} must disclose read-only availability"
            );
        }
        assert_eq!(
            fs::read(fixture.0.join("tracked.txt")).expect("working file"),
            b"after\n"
        );
        assert_eq!(fs::read(&archive).expect("captured source"), before);
    }
}

#[test]
fn public_native_review_notes_preserve_the_human_and_agent_transcript() {
    let fixture = live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve().expect("notes desktop");
    let output = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch public viewer");
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("launch receipt");
    let pid = receipt["data"][0]["viewerPid"].as_u64().expect("owned PID") as u32;
    let viewer = OwnedViewer(pid);
    let result = (|| -> Result<String, String> {
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|error| error.to_string())?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Review notes")
            .map_err(|error| format!("open notes: {error}"))?;
        soda_native_test_support::set_review_note_for_pid(pid, "Please check the after change.")
            .map_err(|error| error.to_string())?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Post note")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let (text, read_only) = soda_native_test_support::review_context_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if text.contains("human: Please check the after change.") && read_only {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("native note transcript was not published: {text}"));
            }
            thread::yield_now();
        }
        let session = receipt["data"][0]["sessionId"]
            .as_str()
            .expect("live session");
        let review = |args: &[&str]| -> Result<serde_json::Value, String> {
            let output = public_sd()
                .arg("review")
                .args(args)
                .current_dir(&fixture.0)
                .output()
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err(format!(
                    "agent review {args:?}: {}",
                    String::from_utf8_lossy(&output.stdout)
                ));
            }
            let envelope: serde_json::Value =
                serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())?;
            let data = &envelope["data"];
            Ok(if data.is_array() {
                data[0].clone()
            } else {
                data.clone()
            })
        };
        let inbox = review(&["inbox", session, "-t", "waiting"])?;
        let task = inbox["tasks"][0]["threadId"]
            .as_str()
            .ok_or_else(|| format!("missing actual native note: {inbox}"))?;
        let claimed = review(&["claim", task, "-s", session, "-a", "phase3-agent"])?;
        assert_eq!(claimed["task"]["claimedBy"], "phase3-agent");
        review(&[
            "reply",
            task,
            "-s",
            session,
            "-a",
            "phase3-agent",
            "-m",
            "Checked the actual after source.",
        ])?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Review notes")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let (text, _) = soda_native_test_support::review_context_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if text.contains("phase3-agent: Checked the actual after source.")
                && text.contains("Claimed by: phase3-agent")
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err(format!("agent transcript not visible: {text}"));
            }
            thread::yield_now();
        }
        soda_native_test_support::select_review_thread_for_pid(pid, 0)
            .map_err(|error| error.to_string())?;
        soda_native_test_support::set_review_note_for_pid(pid, "Please check one more detail.")
            .map_err(|error| error.to_string())?;
        soda_native_test_support::invoke_review_button_for_pid(pid, "Reply to thread")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let (text, _) = soda_native_test_support::review_context_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if text.contains("human: Please check one more detail.") {
                break;
            }
            if Instant::now() >= deadline {
                let log =
                    fs::read_to_string(receipt["data"][0]["logPath"].as_str().expect("viewer log"))
                        .map_err(|error| error.to_string())?;
                return Err(format!("human reply not visible: {text}\n{log}"));
            }
            thread::yield_now();
        }
        let released = review(&[
            "release",
            task,
            "-s",
            session,
            "-a",
            "phase3-agent",
            "-m",
            "Hand back for the next check.",
        ])?;
        assert_eq!(released["task"]["queue"], "waiting");
        review(&["claim", task, "-s", session, "-a", "phase3-agent"])?;
        let resolved = review(&[
            "resolve",
            task,
            "-s",
            session,
            "-a",
            "phase3-agent",
            "-m",
            "Both details verified.",
        ])?;
        assert_eq!(resolved["task"]["status"], "resolved");
        assert_eq!(
            resolved["task"]["messages"]
                .as_array()
                .expect("full transcript")
                .len(),
            3
        );
        assert_eq!(resolved["task"]["lastMessage"], "Both details verified.");
        soda_native_test_support::invoke_review_button_for_pid(pid, "Review notes")
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
        loop {
            let (text, read_only) = soda_native_test_support::review_context_for_pid(pid)
                .map_err(|error| error.to_string())?;
            if text.contains("Resolved") && text.contains("Both details verified.") && read_only {
                return Ok(text);
            }
            if Instant::now() >= deadline {
                return Err(format!("resolved transcript not visible: {text}"));
            }
            thread::yield_now();
        }
    })();
    drop(viewer);
    assert!(
        result
            .unwrap_or_else(|error| {
                let log =
                    fs::read_to_string(receipt["data"][0]["logPath"].as_str().expect("viewer log"))
                        .expect("read owned viewer failure log");
                panic!("public native note reaches transcript: {error}\n{log}");
            })
            .contains("tracked.txt"),
        "transcript must name its source file"
    );
}

#[test]
fn public_native_blame_correlates_old_and_new_text_with_the_selected_source() {
    let fixture = live_repo();
    let _desktop = soda_native_test_support::ActiveDesktop::reserve().expect("blame desktop");
    let output = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("public viewer");
    let receipt: serde_json::Value = serde_json::from_slice(&output.stdout).expect("receipt");
    let pid = receipt["data"][0]["viewerPid"].as_u64().expect("PID") as u32;
    let viewer = OwnedViewer(pid);
    let result = (|| -> Result<(String, String), String> {
        soda_native_test_support::wait_document_contains(pid, "after")
            .map_err(|e| e.to_string())?;
        let read = |button: &str, expected: &str| -> Result<String, String> {
            soda_native_test_support::invoke_review_button_for_pid(pid, button)
                .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
            loop {
                let (text, read_only) = soda_native_test_support::review_context_for_pid(pid)
                    .map_err(|e| e.to_string())?;
                if text.contains(expected) && read_only {
                    return Ok(text);
                }
                if Instant::now() >= deadline {
                    return Err(format!("blame source did not appear: {text}"));
                }
                thread::yield_now();
            }
        };
        Ok((
            read("Blame old", "1: before")?,
            read("Blame new", "1: after")?,
        ))
    })();
    drop(viewer);
    let (old, new) = result.expect("actual native blame source");
    let head = Repository::open(&fixture.0)
        .expect("fixture")
        .head()
        .expect("HEAD")
        .target()
        .expect("OID")
        .to_string();
    assert!(
        old.contains(&head) && old.contains("Review Test") && old.contains("old"),
        "{old}"
    );
    assert!(new.contains("Uncommitted") && new.contains("new"), "{new}");
}

fn native_navigate(root: &Path, session: &str, file: &str, line: &str) -> serde_json::Value {
    let shown = phase3_review(root, &["show", session, "-f", file]);
    phase3_review(
        root,
        &[
            "navigate",
            session,
            "-f",
            file,
            "-l",
            line,
            "-i",
            shown["sourceId"].as_str().expect("focused source"),
            "-g",
            shown["generation"].as_str().expect("focused generation"),
        ],
    )
}

fn phase3_review(root: &Path, args: &[&str]) -> serde_json::Value {
    let output = public_sd()
        .arg("review")
        .args(args)
        .current_dir(root)
        .output()
        .expect("run actual agent review CLI");
    assert!(
        output.status.success(),
        "review {args:?}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let envelope: serde_json::Value = serde_json::from_slice(&output.stdout).expect("review JSON");
    let data = &envelope["data"];
    if data.is_array() {
        data[0].clone()
    } else {
        data.clone()
    }
}

#[test]
fn public_native_hunks_discover_navigate_and_anchor_a_guarded_note() {
    let old = (1..=200)
        .map(|line| format!("source row {line}\n"))
        .collect::<String>();
    let new = old
        .replace("source row 60\n", "PHASE3-HUNK-60\n")
        .replace("source row 140\n", "PHASE3-HUNK-140\n");
    let fixture = live_named_opened_repo("visible.txt", &old, &new);
    let _desktop = soda_native_test_support::ActiveDesktop::reserve().expect("owned desktop");
    let output = public_sd()
        .arg("vdiff")
        .current_dir(&fixture.0)
        .output()
        .expect("launch native");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("launch receipt");
    let pid = receipt["data"][0]["viewerPid"].as_u64().expect("PID") as u32;
    let _viewer = OwnedViewer(pid);
    soda_native_test_support::wait_document_contains(pid, "PHASE3-HUNK-140")
        .expect("real source body");
    let session = receipt["data"][0]["sessionId"].as_str().expect("session");
    let shown = phase3_review(&fixture.0, &["show", session, "-f", "visible.txt"]);
    assert_eq!(
        shown["hunkStatus"], "complete",
        "focused canonical inventory: {shown}"
    );
    let hunks = shown["hunks"].as_array().expect("canonical hunks");
    assert_eq!(hunks.len(), 2, "separate exact change groups");
    assert_eq!(
        shown["diffDigest"],
        "c2a5c82e8385a9ba1ad742fe9232cc39b44a2ed972331b4707de2052ac5891bb"
    );
    assert_eq!(
        hunks[0]["id"],
        "sdh1:ba4fac9e01b2c75de578cc4d401daa4c5d209caab5af642a58a69739bd8782bb"
    );
    assert_eq!(
        hunks[1]["id"],
        "sdh1:01631778c0ff7575c90f519639b739279b8f63d7066f79897fab59a47b392f9b"
    );
    let hunk = hunks[1]["id"].as_str().expect("second canonical hunk");
    assert!(hunk.starts_with("sdh1:") && hunk.len() == "sdh1:".len() + 64);
    assert_eq!(hunks[1]["newStart"], 140);
    let source = shown["sourceId"].as_str().expect("source");
    let generation = shown["generation"].as_str().expect("opaque generation");
    let navigate = phase3_review(
        &fixture.0,
        &[
            "navigate",
            session,
            "-f",
            "visible.txt",
            "-i",
            source,
            "-g",
            generation,
            "-k",
            hunk,
        ],
    );
    let id = navigate["commandId"].as_str().expect("navigation ID");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let command_path = review_sessions::review_session_dir(&workspace, session)
        .join("runtime")
        .join("command.json");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let command: serde_json::Value =
            serde_json::from_slice(&fs::read(&command_path).expect("navigation record"))
                .expect("command JSON");
        if command["id"] == id && command["status"] == "applied" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "actual native hunk application: {command}"
        );
        thread::yield_now();
    }
    let visible =
        soda_native_test_support::visible_text_for_pid(pid).expect("visible native range");
    assert!(
        visible.contains("PHASE3-HUNK-140"),
        "exact second hunk is visible: {visible}"
    );
    let note = phase3_review(
        &fixture.0,
        &[
            "note",
            session,
            "-f",
            "visible.txt",
            "-i",
            source,
            "-g",
            generation,
            "-k",
            hunk,
            "-m",
            "Check this exact hunk.",
        ],
    );
    assert_eq!(note["task"]["anchor"]["hunkId"], hunk);
    assert_eq!(note["task"]["anchor"]["file"], "visible.txt");
    fs::write(
        fixture.0.join("visible.txt"),
        new.replace("PHASE3-HUNK-140", "PHASE3-HUNK-UPDATED"),
    )
    .expect("change the actual source after the guarded note");
    let stale = public_sd()
        .arg("review")
        .args([
            "note",
            session,
            "-f",
            "visible.txt",
            "-i",
            source,
            "-g",
            generation,
            "-k",
            hunk,
            "-m",
            "This stale snapshot must be refused.",
        ])
        .current_dir(&fixture.0)
        .output()
        .expect("actual stale request");
    let refused: serde_json::Value =
        serde_json::from_slice(&stale.stdout).expect("structured refusal");
    assert_eq!(
        refused["ok"], false,
        "stale request must have a truthful error: {refused}"
    );
    assert!(refused["error"]
        .as_str()
        .expect("explicit reason")
        .contains("snapshot changed"));
    let inbox = phase3_review(&fixture.0, &["inbox", session]);
    assert_eq!(inbox["tasks"].as_array().expect("journal tasks").len(), 1);
    assert_eq!(
        inbox["tasks"][0]["messages"][0]["body"],
        "Check this exact hunk."
    );
    soda_native_test_support::wait_document_contains(pid, "PHASE3-HUNK-UPDATED")
        .expect("actual changed source still reaches the viewer");
    let changed = phase3_review(&fixture.0, &["show", session, "-f", "visible.txt"]);
    assert_eq!(
        changed["diffDigest"],
        "6f506ceca75def9fc45fc8b453671ce6f5c5d56e4a01a663b94717658e6d171d"
    );
    assert_eq!(
        changed["hunks"][0]["id"],
        "sdh1:0ac9184836e3d7aa4f6c8232815f01ae463cd1d71d76e9dcf8ea92831931e222"
    );
    assert_eq!(
        changed["hunks"][1]["id"],
        "sdh1:1093ea4b8e2c5e663b48e83df30f5721461fdb3b46e1e8a1e9ad0205f6b1c44e"
    );
}

fn phase3_context_text(pid: u32, button: &str, expected: &str) -> String {
    soda_native_test_support::invoke_review_button_for_pid(pid, button)
        .expect("invoke native context");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let (text, read_only) =
            soda_native_test_support::review_context_for_pid(pid).expect("native transcript");
        if text.contains(expected) && read_only {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "source-correlated native {button}, expected {expected}: {text}"
        );
        thread::yield_now();
    }
}

#[test]
fn public_native_history_blame_keeps_both_commits_after_head_moves() {
    let (fixture, first) = history_source_live_repo();
    let repository = Repository::open(&fixture.0).expect("history repository");
    let head = repository.head().expect("HEAD").target().expect("head OID");
    let _desktop =
        soda_native_test_support::ActiveDesktop::reserve().expect("history context desktop");
    let output = public_sd()
        .args(["vdiff", "..."])
        .current_dir(&fixture.0)
        .output()
        .expect("public history viewer");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("history receipt");
    let pid = receipt["data"][0]["viewerPid"].as_u64().expect("PID") as u32;
    let _viewer = OwnedViewer(pid);
    soda_native_test_support::wait_document_contains(pid, "1 + history-worktree")
        .expect("initial working source");
    let session = receipt["data"][0]["sessionId"].as_str().expect("session");
    let source = head.to_string();
    soda_native_test_support::select_history_source_for_pid(pid, &source[..8])
        .expect("select advertised history source");
    soda_native_test_support::wait_document_contains(pid, "1 + history-two")
        .expect("confirmed selected history source");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let session_dir = review_sessions::review_session_dir(&workspace, session);
    wait_structure_bound_oid(&session_dir, &source);
    let mut target = phase3_review(
        &fixture.0,
        &["show", session, "-f", "tracked.txt", "-i", &source],
    );
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let output = public_sd()
            .arg("review")
            .args([
                "navigate",
                session,
                "-f",
                target["fileId"].as_str().expect("exact file"),
                "-i",
                &source,
                "-g",
                target["generation"].as_str().expect("source generation"),
                "-k",
                target["hunks"][0]["id"].as_str().expect("source hunk"),
            ])
            .current_dir(&fixture.0)
            .output()
            .expect("run actual history navigation");
        let envelope: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("history navigation JSON");
        if output.status.success() {
            let navigation = &envelope["data"];
            phase3_wait_navigation(
                &fixture.0,
                session,
                navigation["commandId"].as_str().expect("navigation"),
            );
            break;
        }
        let error = envelope["error"].as_str().unwrap_or_default();
        if error.contains("review writer is busy") && Instant::now() < deadline {
            thread::yield_now();
            continue;
        }
        assert!(
            (error.contains("native context snapshot changed")
                || error.contains("native context source is not ready"))
                && Instant::now() < deadline,
            "history navigation: {envelope}"
        );
        target = phase3_review(
            &fixture.0,
            &["show", session, "-f", "tracked.txt", "-i", &source],
        );
        thread::yield_now();
    }
    soda_native_test_support::wait_document_contains(pid, "1 + history-two")
        .expect("selected new-side history source");
    let old = phase3_context_text(pid, "Blame old", "1: history-one");
    let new = phase3_context_text(pid, "Blame new", "1: history-two");
    assert!(old.contains(&first) && old.contains("Review Test"), "{old}");
    assert!(
        new.contains(&head.to_string()) && new.contains("Review Test"),
        "{new}"
    );
    let session = receipt["data"][0]["sessionId"].as_str().expect("session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let structure_path =
        review_sessions::review_session_dir(&workspace, session).join("structure.json");
    let before: serde_json::Value =
        serde_json::from_slice(&fs::read(&structure_path).expect("structure"))
            .expect("structure JSON");
    fs::write(fixture.0.join("tracked.txt"), "history-three\n").expect("next source");
    let mut index = repository.index().expect("index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("index next source");
    index.write().expect("persist index");
    let tree = repository
        .find_tree(index.write_tree().expect("write tree"))
        .expect("tree");
    let parent = repository.find_commit(head).expect("parent");
    let signature = Signature::now("Later Author", "later@example.invalid").expect("later author");
    let next = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-three",
            &tree,
            &[&parent],
        )
        .expect("move HEAD");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let structure: serde_json::Value =
            serde_json::from_slice(&fs::read(&structure_path).expect("refresh structure"))
                .expect("refresh JSON");
        let labels = soda_native_test_support::history_combo_labels_for_pid(pid)
            .expect("current source catalogue");
        if structure["inventoryRevision"].as_u64() > before["inventoryRevision"].as_u64()
            && labels
                .iter()
                .any(|label| label.contains(&next.to_string()[..8]))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "pinned source refresh: {structure}"
        );
        thread::yield_now();
    }
    let pinned = phase3_context_text(pid, "Blame new", "1: history-two");
    assert!(
        pinned.contains(&head.to_string()) && pinned.contains("Review Test"),
        "{pinned}"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("tracked.txt")).expect("actual worktree"),
        "history-three\n"
    );
    let focused = phase3_review(
        &fixture.0,
        &[
            "show",
            session,
            "-f",
            "tracked.txt",
            "-i",
            &head.to_string(),
        ],
    );
    assert_eq!(focused["sourceId"], head.to_string());
    assert_eq!(focused["hunkStatus"], "complete");
    assert_eq!(
        focused["hunks"]
            .as_array()
            .expect("selected-source hunks")
            .len(),
        1
    );
    soda_native_test_support::select_history_source_for_pid(pid, "Working set")
        .expect("restore advertised working source");
    soda_native_test_support::wait_document_contains(pid, "1 + history-three")
        .expect("confirmed restored working source");
    let working = phase3_review(
        &fixture.0,
        &["show", session, "-f", "tracked.txt", "-i", "workingSet"],
    );
    let restored = phase3_review(
        &fixture.0,
        &[
            "navigate",
            session,
            "-f",
            working["fileId"].as_str().expect("working file"),
            "-i",
            "workingSet",
            "-g",
            working["generation"].as_str().expect("working generation"),
            "-k",
            working["hunks"][0]["id"].as_str().expect("working hunk"),
        ],
    );
    phase3_wait_navigation(
        &fixture.0,
        session,
        restored["commandId"].as_str().expect("restore navigation"),
    );
    soda_native_test_support::wait_document_contains(pid, "1 + history-three")
        .expect("actual restored source");
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("preserved worktree"),
        b"history-three\n"
    );
}

fn phase3_wait_navigation(root: &Path, session: &str, id: &str) {
    let workspace = review_sessions::repo_workspace_dir(root).expect("workspace");
    let path = review_sessions::review_session_dir(&workspace, session)
        .join("runtime")
        .join("command.json");
    let deadline = Instant::now() + NATIVE_LIVE_TIMEOUT;
    loop {
        let command: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).expect("command")).expect("command JSON");
        if command["id"] == id && command["status"] == "applied" {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "exact visible navigation acknowledgement: {command}"
        );
        thread::yield_now();
    }
}

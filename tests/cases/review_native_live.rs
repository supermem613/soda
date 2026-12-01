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
                moved_from: None,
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
                moved_from: None,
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
                moved_from: None,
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
    static ISOLATED_HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let home = ISOLATED_HOME.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("soda-native-live-home-{}", Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("create isolated live test home");
        dir
    });
    let mut command = Command::new(
        candidate_executable().unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_sd"))),
    );
    command.arg("--home").arg(home);
    command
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
                moved_from: None,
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
    let held_old_source = live_source_adopt(&session);
    let live = live_source_runtime(&session, &held_old, commands.clone(), pending.clone());
    let files = held_old.files.clone();
    let generation = held_old.generation;
    thread::Builder::new()
        .name("soda-native-live-sta-test".to_owned())
        .spawn(move || {
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
    let newer_source = live_source_adopt(&session);
    let newer = newer_source.adopt.clone();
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
        queue.push_back(newer_source);
    }
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for newer adopt");
    let refreshed = soda_native_test_support::wait_document_contains(pid, LIVE_FIRST_REFRESHED)
        .expect("native after newer adopt");
    assert!(
        refreshed.contains(LIVE_FIRST_REFRESHED),
        "newer adopt must present rewritten source before the held older result, got {refreshed}"
    );
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(held_old_source);
    }
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for held older adopt");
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
    let live = live_source_runtime(&session, &initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-fatal-adopt".to_owned())
        .spawn(move || {
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for poisoned adopt");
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
    let initial_source = live_source_adopt(&session);
    let live = live_source_runtime(&session, &initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-source-notice".to_owned())
        .spawn(move || {
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
    let mut notice_adopt = initial_source;
    notice_adopt.adopt.generation = notice_adopt.adopt.generation.saturating_add(1);
    notice_adopt.adopt.error = Some(LIVE_SOURCE_NOTICE.to_owned());
    if let Some(file) = notice_adopt
        .adopt
        .files
        .get_mut(notice_adopt.adopt.selected)
    {
        file.notice = Some(LIVE_SOURCE_NOTICE.to_owned());
    }
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(notice_adopt);
    }
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for source-notice adopt");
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
    let initial_source = live_source_adopt(&session);
    let live = live_source_runtime(&session, &initial, commands.clone(), pending.clone());
    let files = initial.files.clone();
    let generation = initial.generation;
    thread::Builder::new()
        .name("soda-native-live-notice-refresh".to_owned())
        .spawn(move || {
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
    let mut notice_source = initial_source.clone();
    notice_source.adopt = notice_adopt.clone();
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(notice_source);
    }
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for source-notice adopt");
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
    let mut loading_source = initial_source;
    loading_source.adopt = loading.clone();
    {
        let mut queue = pending.lock().expect("pending adopt queue");
        queue.push_back(loading_source);
    }
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for notice refresh loading");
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
    commands: mpsc::Sender<soda_windows::SourceLiveCommand>,
    pending: Arc<Mutex<VecDeque<soda_windows::SourceViewerAdopt>>>,
) -> soda_windows::SourceRuntime {
    let snapshot = session.snapshot();
    soda_windows::SourceRuntime {
        generation: adopt.generation,
        commands,
        pending,
        active_file_identity: adopt.active_file_identity.clone(),
        file_identities: adopt.file_identities.clone(),
        sources: snapshot
            .sources
            .iter()
            .map(|source| soda_ui_contract::NativeSourceEntry {
                id: source.id.clone(),
                label: source.label.clone(),
                author: source.user.clone(),
                date: source.date.clone(),
            })
            .collect(),
        source_identity: live_test_source_identity(&snapshot.source_identity),
        bound_oid: snapshot.bound_history_oid.clone(),
        binding_revision: snapshot.binding_revision,
        inventory_revision: snapshot.inventory_revision,
    }
}

fn live_test_source_identity(
    identity: &soda_rs::review_native_session::SourceIdentity,
) -> soda_windows::SourceIdentity {
    match identity {
        soda_rs::review_native_session::SourceIdentity::WorkingSet => {
            soda_windows::SourceIdentity::WorkingSet
        }
        soda_rs::review_native_session::SourceIdentity::History { oid } => {
            soda_windows::SourceIdentity::History { oid: oid.clone() }
        }
        soda_rs::review_native_session::SourceIdentity::Unspecified => {
            soda_windows::SourceIdentity::Unspecified
        }
    }
}

fn live_source_adopt(
    session: &soda_rs::review_native_session::NativeReviewSession,
) -> soda_windows::SourceViewerAdopt {
    let snapshot = session.snapshot();
    soda_windows::SourceViewerAdopt {
        actions_enabled: session.supports_actions(),
        navigation_row: None,
        adopt: live_test_adopt(session),
        merge_files: session.merge_file_actions(),
        merge_transaction: session.merge_transaction(),
        inline_notes: session.inline_notes_snapshot(),
        sources: snapshot
            .sources
            .iter()
            .map(|source| soda_ui_contract::NativeSourceEntry {
                id: source.id.clone(),
                label: source.label.clone(),
                author: source.user.clone(),
                date: source.date.clone(),
            })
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
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for deferred history catalogue");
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
                Ok(soda_windows::SourceLiveCommand::RequestHistory { oid, .. }) => break oid,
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for history adopt");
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for pinned refresh");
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
            let result = soda_windows::run_live_sources(
                files,
                generation,
                move || {
                    ready_tx
                        .send(soda_windows::current_ui_thread())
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
                Ok(soda_windows::SourceLiveCommand::RequestHistory { oid, .. }) => break oid,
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for A adopt");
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
    soda_windows::wake_ui_thread(ui_thread).expect("wake STA for failed B adopt");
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
    let labels = soda_native_test_support::history_combo_labels_for_pid(pid)
        .expect("ellipsis empty catalogue must expose the History source ComboBox");
    drop(viewer);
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
    assert_eq!(details["window"], "native");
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
    fs::write(fixture.0.join("tracked.txt"), "history-mutated\n")
        .expect("rewrite worktree after public CLI history bind");
    soda_native_test_support::refresh_source_for_pid(pid).expect("refresh pinned history with F5");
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
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select first advertised history oid");
    let first_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    assert_eq!(first_text, HISTORY_ONE_PANE);
    // Repository root, history source group, and one file.
    wait_tree_count(pid, 3);
    soda_native_test_support::select_history_source_for_pid(pid, &empty[..8])
        .expect("select advertised empty history commit");
    wait_tree_count(pid, 0);
    let text = wait_pane_text(pid, "No changed files");
    let label = soda_native_test_support::current_history_source_label_for_pid(pid)
        .expect("empty-commit ComboBox label");
    drop(viewer);
    assert!(
        label.contains(&empty[..8]),
        "empty commit must pin the empty oid in the selector, got {label}"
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
    soda_native_test_support::select_history_source_for_pid(pid, &first[..8])
        .expect("select committed source A");
    let bound_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    assert_eq!(bound_text, HISTORY_ONE_PANE);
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
        let text = soda_native_test_support::document_text_for_pid(pid).unwrap_or_default();
        let tree = soda_native_test_support::tree_item_count(pid).unwrap_or(0);
        let label =
            soda_native_test_support::current_history_source_label_for_pid(pid).unwrap_or_default();
        if text == "1 + history-two" {
            panic!(
                "queued B failure must keep committed A; tree={tree}; label={label}; text={text}"
            );
        }
        if label.contains(&first[..8]) && text == HISTORY_ONE_PANE && tree == populated_tree_rows {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queued B failure did not snap ComboBox back to committed A; tree={tree}; label={label}; text={text}"
        );
        thread::yield_now();
    }
    let kept_text = wait_pane_text(pid, HISTORY_ONE_PANE);
    drop(viewer);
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

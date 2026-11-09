use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use git2::{Repository, Signature};
use serde_json::json;
use soda_rs::review_live_watch::{ReviewLiveMode, ReviewLiveState};
use soda_rs::review_native_session::NativeReviewSession;
use soda_rs::review_sessions::{
    self, BindReviewSessionInput, ReviewRuntimeKind, ReviewSessionRuntimeInput,
    ReviewSessionSurface,
};
use soda_rs::sidecar::OpenedFile;
use soda_rs::workspace_init;
use soda_rs::workspace_paths::WorkspacePaths;
use soda_rs::workspace_store::WorkspaceStore;
use uuid::Uuid;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn live_repo() -> (Fixture, String) {
    live_repo_open("default")
}

fn live_repo_open(changelist: &str) -> (Fixture, String) {
    let root = std::env::temp_dir().join(format!("soda-native-session-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create fixture directory");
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
    let head = repository
        .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
        .expect("commit fixture")
        .to_string();
    let have_rev = tree
        .get_path(Path::new("tracked.txt"))
        .expect("read fixture blob")
        .id()
        .to_string();
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join("tracked.txt"), "after\n").expect("write worktree change");
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &root).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree);
    if changelist != "default" {
        store
            .create_changelist(changelist, changelist, "2026-01-01T00:00:00.000Z")
            .expect("create pending changelist");
    }
    store
        .open_file(
            changelist,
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
    (Fixture(root), head)
}

#[test]
fn plain_vdiff_launch_reports_native_window_not_browser_worker() {
    let (fixture, _) = live_repo();
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["vdiff", "-w"])
        .current_dir(&fixture.0)
        .output()
        .expect("run sd vdiff -w");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let envelope: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse vdiff launch envelope");
    let launch = envelope["data"][0]
        .as_object()
        .expect("native vdiff launch details");
    assert_eq!(
        launch.get("window").and_then(serde_json::Value::as_str),
        Some("native")
    );
}

#[test]
fn vdiff_rejects_static_html_export_with_native_only_guidance() {
    let (fixture, _) = live_repo();
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["vdiff", "-o", "review.html"])
        .current_dir(&fixture.0)
        .output()
        .expect("run static vdiff export request");

    assert_eq!(output.status.code(), Some(1));
    let response: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse static-export refusal");
    let error = response["error"]
        .as_str()
        .expect("static-export refusal must include an error");
    assert!(
        error.contains("static HTML export has been removed"),
        "{error}"
    );
    assert!(error.contains("Use sd diff for JSON capture"), "{error}");
}

#[test]
fn live_working_tree_session_binds_inventory_and_rejects_stale_hydration() {
    let (fixture, _) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-tree session");
    let snapshot = session.snapshot();
    let session_id = snapshot
        .session_id
        .as_deref()
        .expect("live session must bind a review session");
    assert_eq!(snapshot.live.mode, ReviewLiveMode::On);
    assert_eq!(snapshot.live.state, ReviewLiveState::Live);
    assert!(
        snapshot
            .capabilities
            .iter()
            .any(|capability| capability == "navigate"),
        "live session must advertise navigate for the agent control bridge"
    );
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == "default" && !file.hydrated),
        "inventory must list the pending file without a hydrated body: {:?}",
        snapshot.files
    );
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let bound = review_sessions::list_review_sessions(&workspace)
        .expect("list sessions")
        .into_iter()
        .find(|entry| entry.session_id == session_id)
        .expect("bound session is visible to the agent inventory");
    assert_eq!(
        bound.runtime.as_ref().map(|runtime| runtime.kind.clone()),
        Some(ReviewRuntimeKind::NativeViewer)
    );

    let generation = snapshot.generation;
    let hydrated = session
        .hydrate_selected(generation)
        .expect("hydrate current generation")
        .expect("selected file body");
    assert_eq!(hydrated["path"], "tracked.txt");
    assert_eq!(hydrated["newContent"], "after\n");
    assert!(
        session
            .hydrate_selected(generation.saturating_sub(1))
            .expect("stale hydrate is not an I/O error")
            .is_none(),
        "stale generation must not adopt a file body"
    );

    session.refresh().expect("refresh live session");
    let refreshed = session.snapshot();
    assert!(refreshed.generation > generation);
    assert!(
        session
            .hydrate_selected(generation)
            .expect("pre-refresh generation")
            .is_none(),
        "refresh must invalidate in-flight hydration"
    );
    session.close().expect("dispose live session");
}

#[test]
// This proves session refresh only; it does not exercise the viewer watcher, adoption, or paint.
fn live_session_refresh_replaces_the_selected_current_source() {
    let (fixture, _) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-tree session");
    assert!(
        session.select_file("tracked.txt", Some("default")),
        "select the current working-tree source"
    );

    let initial_snapshot = session.snapshot();
    let initial = session
        .hydrate_selected(initial_snapshot.generation)
        .expect("hydrate initial live source")
        .expect("initial live source record");
    assert_eq!(initial["newContent"], "after\n");

    let refreshed_content = "refreshed-session-content\n";
    fs::write(fixture.0.join("tracked.txt"), refreshed_content)
        .expect("rewrite current-file source");
    let refreshed_snapshot = session.refresh().expect("refresh live source session");
    let refreshed = session
        .hydrate_selected(refreshed_snapshot.generation)
        .expect("hydrate refreshed live source")
        .expect("refreshed live source record");

    assert_eq!(refreshed["newContent"], refreshed_content);
    assert_ne!(refreshed["newContent"], initial["newContent"]);
    session.close().expect("dispose live session");
}

#[test]
fn missing_stream_is_a_visible_source_error() {
    let (fixture, _) = live_repo();
    let error = match NativeReviewSession::open_live(
        &fixture.0,
        &["-s".to_owned(), "missing-stream".to_owned()],
    ) {
        Ok(_) => panic!("missing stream must not open as an empty live session"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("missing-stream"),
        "source error must name the missing stream, got {error}"
    );
}

#[test]
fn captured_session_is_not_a_live_bound_session() {
    let session = NativeReviewSession::captured(vec![serde_json::json!({
        "kind": "file",
        "path": "tracked.txt",
        "cl": "default",
        "action": "edit",
        "oldContent": "before\n",
        "newContent": "after\n"
    })]);
    let snapshot = session.snapshot();
    assert_eq!(snapshot.session_id, None);
    assert_eq!(snapshot.live.mode, ReviewLiveMode::Off);
    assert_eq!(snapshot.live.state, ReviewLiveState::Idle);
    assert!(snapshot.capabilities.is_empty());
    assert!(
        session
            .hydrate_selected(snapshot.generation)
            .expect("captured hydrate")
            .is_none(),
        "captured input has no lazy live hydration"
    );
}

#[test]
fn pending_changelist_stream_commit_and_history_load() {
    let (fixture, head) = live_repo_open("reviewed");
    let changelist = NativeReviewSession::open_live(&fixture.0, &["reviewed".to_owned()])
        .expect("open pending changelist source");
    let snapshot = changelist.snapshot();
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == "reviewed"),
        "changelist inventory: {:?}",
        snapshot.files
    );
    let hydrated = changelist
        .hydrate_selected(snapshot.generation)
        .expect("hydrate changelist")
        .expect("changelist file body");
    assert_eq!(hydrated["path"], "tracked.txt");
    changelist.close().expect("dispose changelist session");

    let stream =
        NativeReviewSession::open_live(&fixture.0, &["-s".to_owned(), "default".to_owned()])
            .expect("open stream source");
    assert!(
        stream
            .snapshot()
            .files
            .iter()
            .any(|file| file.path == "tracked.txt"),
        "stream inventory: {:?}",
        stream.snapshot().files
    );
    stream.close().expect("dispose stream session");

    let commit = NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), head.clone()])
        .expect("open commit source");
    let snapshot = commit.snapshot();
    assert!(
        snapshot.files.iter().any(|file| file.path == "tracked.txt"),
        "commit inventory: {:?}",
        snapshot.files
    );
    let hydrated = commit
        .hydrate_selected(snapshot.generation)
        .expect("hydrate commit")
        .expect("commit file body");
    assert_eq!(hydrated["path"], "tracked.txt");
    commit.close().expect("dispose commit session");

    let history = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open history source");
    let snapshot = history.snapshot();
    assert!(
        !snapshot.sources.is_empty(),
        "history source must publish commit inventory"
    );
    assert!(
        snapshot.sources.iter().any(|source| source.id == head),
        "history inventory must include HEAD: {:?}",
        snapshot.sources
    );
    history.close().expect("dispose history session");
}

#[test]
fn missing_commit_is_a_visible_source_error() {
    let (fixture, _) = live_repo();
    let error = match NativeReviewSession::open_live(
        &fixture.0,
        &["deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_owned()],
    ) {
        Ok(_) => panic!("missing commit must not open as an empty live session"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef"),
        "source error must name the missing commit, got {error}"
    );
}

#[test]
fn pending_navigate_selects_inventory_file_and_acks() {
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    let generation = session.snapshot().generation;
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-1",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize navigate command"),
    )
    .expect("write navigate command");
    let applied = session
        .apply_pending_navigation()
        .expect("apply navigate")
        .expect("pending navigate exists");
    assert!(applied.generation > generation);
    assert_eq!(
        applied.selected.as_ref().map(|(path, _)| path.as_str()),
        Some("tracked.txt")
    );
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("runtime").join("command.json")).expect("read ack"),
    )
    .expect("parse ack");
    assert_eq!(command["status"], "accepted");
    assert_eq!(
        session.pending_visible_navigation(),
        Some(&("nav-1".to_owned(), Some(1))),
        "apply must keep the destination line until STA visible ack"
    );
    let again = session
        .apply_pending_navigation()
        .expect("re-read unacked navigate");
    assert!(
        again.is_none(),
        "same unacked navigate must not bump generation"
    );
    session.close().expect("dispose navigated session");
}

#[test]
fn acknowledge_visible_navigation_surfaces_persistence_failure() {
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-persist",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize persist navigate"),
    )
    .expect("write persist navigate");
    session
        .apply_pending_navigation()
        .expect("apply persist navigate")
        .expect("pending persist navigate exists");
    fs::remove_file(session_dir.join("runtime").join("command.json"))
        .expect("remove command file to fail persistence");
    let error = session
        .acknowledge_visible_navigation("nav-persist", true, None)
        .expect_err("missing command file must not look like a successful ack");
    let message = error.to_string();
    assert!(
        message.contains("nav-persist"),
        "persistence failure must name the command, got {message}"
    );
    session.close().expect("dispose persist-failure session");
}

#[test]
fn acknowledge_stale_command_id_keeps_newer_accepted() {
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-old",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize older navigate"),
    )
    .expect("write older navigate");
    session
        .apply_pending_navigation()
        .expect("apply older navigate")
        .expect("older pending navigate exists");
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-new",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize newer navigate"),
    )
    .expect("write newer navigate");
    session
        .apply_pending_navigation()
        .expect("apply newer navigate")
        .expect("newer pending navigate exists");
    session
        .acknowledge_visible_navigation("nav-old", true, None)
        .expect("stale command id must not fail newer pending command");
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("runtime").join("command.json"))
            .expect("read newer command after stale ack"),
    )
    .expect("parse newer command after stale ack");
    assert_eq!(command["id"], "nav-new");
    assert_eq!(
        command["status"], "accepted",
        "stale ack must not apply or fail the newer command, got {command}"
    );
    session
        .acknowledge_visible_navigation("nav-new", true, None)
        .expect("matching newer command must persist Applied");
    let applied: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(session_dir.join("runtime").join("command.json"))
            .expect("read Applied newer command"),
    )
    .expect("parse Applied newer command");
    assert_eq!(applied["id"], "nav-new");
    assert_eq!(
        applied["status"], "applied",
        "matching newer command must become Applied, got {applied}"
    );
    session.close().expect("dispose stale-id session");
}

#[test]
fn pending_command_hides_navigate_capability() {
    let (fixture, _) = live_repo();
    let session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    assert!(
        session
            .snapshot()
            .capabilities
            .iter()
            .any(|value| value == "navigate"),
        "idle live session must advertise navigate"
    );
    fs::write(
        session
            .session_dir()
            .expect("bound session directory")
            .join("runtime")
            .join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-pending",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize pending navigate"),
    )
    .expect("write pending navigate");
    assert!(
        !session
            .snapshot()
            .capabilities
            .iter()
            .any(|value| value == "navigate"),
        "pending unconsumed navigate must not be advertised"
    );
    session.close().expect("dispose pending session");
}

#[test]
fn stale_generation_does_not_hydrate_current_selection() {
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    let generation = session.snapshot().generation;
    session
        .select_generation("tracked.txt", None, generation + 1)
        .expect("bind the current generation");
    assert!(session
        .hydrate_selected(generation)
        .expect("stale hydrate is not a source error")
        .is_none());
    assert!(session
        .hydrate_selected(generation + 1)
        .expect("current hydrate")
        .is_some());
    session
        .select_generation("tracked.txt", None, generation)
        .expect("older generation is not an error");
    assert_eq!(
        session.snapshot().generation,
        generation + 1,
        "older select must not rewind the current generation"
    );
    let rejected = session.select_generation("tracked.txt", None, 0);
    assert!(
        rejected.is_err(),
        "generation 0 must be rejected, got {rejected:?}"
    );
    session.close().expect("dispose stale-generation session");
}

fn history_source_repo() -> (Fixture, String, String) {
    let root = std::env::temp_dir().join(format!("soda-native-history-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create history fixture directory");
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
    let head = repository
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
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    fs::write(root.join("tracked.txt"), "history-worktree\n").expect("write worktree change");
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &root).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree);
    store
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
    (Fixture(root), first.to_string(), head.to_string())
}

#[test]
fn live_history_source_binds_advertised_full_oid() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history working-set session");
    let before = session.snapshot();
    let session_id = before
        .session_id
        .clone()
        .expect("history session must keep the bound review session");
    assert!(
        before
            .sources
            .iter()
            .any(|source| source.id == first && source.id.len() == 40),
        "history catalogue must advertise the first full oid {first}, got {:?}",
        before.sources
    );
    assert!(
        before
            .sources
            .iter()
            .any(|source| source.id == head && source.id.len() == 40),
        "history catalogue must advertise the head full oid {head}, got {:?}",
        before.sources
    );
    assert!(
        before
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == "default"),
        "initial HistoryWorkingSet inventory stays the working set, got {:?}",
        before.files
    );
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.session_id.as_deref(),
        Some(session_id.as_str()),
        "history bind must keep the same session id"
    );
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == first),
        "bound history inventory must use the selected full oid, got {:?}",
        snapshot.files
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate bound history source")
        .expect("selected history file body");
    assert_eq!(hydrated["path"], "tracked.txt");
    assert_eq!(
        hydrated["newContent"], "history-one\n",
        "bound history must hydrate the selected commit, not the worktree or HEAD, got {hydrated}"
    );
    let display = soda_rs::review_display::project_captured_file(&hydrated)
        .expect("project bound history body");
    assert_eq!(
        display.notice, None,
        "history hydrate must present full source, got notice {:?}",
        display.notice
    );
    assert_eq!(display.new.text(), "history-one\n");
    session.close().expect("dispose history bind session");
}

#[test]
fn live_history_refresh_keeps_bound_oid() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    fs::write(fixture.0.join("tracked.txt"), "history-worktree-later\n")
        .expect("change worktree after bind");
    let refreshed = session.refresh().expect("refresh bound history");
    assert_eq!(refreshed.bound_history_oid.as_deref(), Some(first.as_str()));
    let hydrated = session
        .hydrate_selected(refreshed.generation)
        .expect("hydrate refreshed history")
        .expect("bound history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose history refresh session");
}

#[test]
fn live_history_rejects_unadvertised_oid() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let rejected = session.select_history_source("not-an-advertised-oid");
    assert!(
        rejected.is_err(),
        "unadvertised oid must fail, got {rejected:?}"
    );
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(first.as_str()));
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate retained source")
        .expect("retained history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session
        .close()
        .expect("dispose unadvertised history session");
}

#[test]
fn live_history_bypasses_pending_changelist_name() {
    let (fixture, first, _) = history_source_repo();
    let status = soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree);
    store
        .create_changelist("reviewed", "pending-name", "2026-01-01T00:00:00.000Z")
        .expect("create pending changelist");
    fs::write(fixture.0.join("tracked.txt"), "pending-name\n").expect("write pending-name body");
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let snapshot = session.snapshot();
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate history through pending-name")
        .expect("history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session
        .close()
        .expect("dispose pending-name history session");
}

#[test]
fn live_history_empty_source_is_success() {
    let (fixture, _, empty) = history_empty_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&empty)
        .expect("empty history source is success");
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(empty.as_str()));
    assert!(
        snapshot.files.is_empty(),
        "empty source has no changed files, got {:?}",
        snapshot.files
    );
    assert_eq!(snapshot.error, None);
    assert!(session
        .hydrate_selected(snapshot.generation)
        .expect("empty source hydrate is not an error")
        .is_none());
    session.close().expect("dispose empty history session");
}

#[test]
fn live_history_restore_working_set() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    session
        .restore_history_working_set()
        .expect("restore initial history working set");
    let snapshot = session.snapshot();
    assert_eq!(snapshot.session_id.as_deref(), Some(session_id.as_str()));
    assert_eq!(snapshot.bound_history_oid, None);
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == "default"),
        "restored inventory is the working set, got {:?}",
        snapshot.files
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate restored working set")
        .expect("working-set body");
    assert_eq!(hydrated["newContent"], "history-worktree\n");
    session.close().expect("dispose restored history session");
}

#[test]
fn live_history_queued_source_supersedes_before_auth() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .request_history_source(&first)
        .expect("stage first source");
    session
        .request_history_source(&head)
        .expect("queue head before authorization");
    session
        .authorize_pending_history_source()
        .expect("authorize latest pending source");
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(head.as_str()));
    assert_eq!(snapshot.pending_history_oid, None);
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate authorized head")
        .expect("head body");
    assert_eq!(hydrated["newContent"], "history-two\n");
    session.close().expect("dispose superseded history session");
}

#[test]
fn live_history_commit_keeps_a_when_queued_b_fails() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .request_history_source(&first)
        .expect("stage first source");
    session
        .prepare_pending_history_source()
        .expect("prepare first source");
    session
        .request_history_source(&head)
        .expect("queue head during authorized write");
    session
        .commit_prepared_history_source()
        .expect("commit first source");
    let after_a = session.snapshot();
    assert_eq!(after_a.bound_history_oid.as_deref(), Some(first.as_str()));
    assert_eq!(after_a.pending_history_oid.as_deref(), Some(head.as_str()));
    let rejected = session.request_history_source("not-an-advertised-oid");
    assert!(
        rejected.is_err(),
        "invalid queued replacement must fail before auth, got {rejected:?}"
    );
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(first.as_str()));
    assert_eq!(snapshot.pending_history_oid.as_deref(), Some(head.as_str()));
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate committed A")
        .expect("A body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose queued-B history session");
}

#[test]
fn live_history_keeps_session_navigation() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let session_dir = session
        .session_dir()
        .expect("bound session directory")
        .to_path_buf();
    fs::write(
        session_dir.join("runtime").join("command.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "type": "navigate",
            "id": "nav-history",
            "ts": "2026-01-01T00:00:00.000Z",
            "status": "accepted",
            "target": { "file": "tracked.txt", "line": 1 }
        }))
        .expect("serialize navigate command"),
    )
    .expect("write navigate command");
    let applied = session
        .apply_pending_navigation()
        .expect("apply history navigate")
        .expect("pending navigate exists");
    assert_eq!(applied.session_id.as_deref(), Some(session_id.as_str()));
    assert_eq!(
        applied
            .selected
            .as_ref()
            .map(|(path, cl)| (path.as_str(), cl.as_str())),
        Some(("tracked.txt", first.as_str()))
    );
    assert_eq!(
        session.pending_visible_navigation(),
        Some(&("nav-history".to_owned(), Some(1)))
    );
    session.close().expect("dispose history navigation session");
}

fn history_empty_repo() -> (Fixture, String, String) {
    let root = std::env::temp_dir().join(format!("soda-native-history-empty-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create empty history fixture");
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
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &root).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let _store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree);
    (Fixture(root), first.to_string(), empty.to_string())
}

fn history_unborn_repo() -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-history-unborn-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create unborn history fixture");
    Repository::init(&root).expect("initialize unborn git repository");
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    Fixture(root)
}

#[test]
fn live_working_set_without_ellipsis_has_no_history_selector() {
    let (fixture, _) = live_repo();
    let session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-set session");
    assert!(
        !session.snapshot().history_selector,
        "plain vdiff must not enable the history selector"
    );
    session.close().expect("dispose working-set session");
}

#[test]
fn live_history_ellipsis_keeps_selector_when_catalogue_empty() {
    let fixture = history_unborn_repo();
    let session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session on empty catalogue");
    let snapshot = session.snapshot();
    assert!(
        snapshot.history_selector,
        "ellipsis history context must keep the selector when the catalogue is empty"
    );
    assert!(
        snapshot.sources.is_empty(),
        "empty catalogue has no advertised oids, got {:?}",
        snapshot.sources
    );
    session
        .close()
        .expect("dispose empty-catalogue history session");
}

#[test]
fn live_history_catalogue_reorder_keeps_bound_file() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let selected = session.snapshot().selected.clone();
    let repository = Repository::open(&fixture.0).expect("open history fixture");
    fs::write(fixture.0.join("tracked.txt"), "history-three\n").expect("write third history");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("add third history file");
    index.write().expect("persist third index");
    let tree = repository
        .find_tree(index.write_tree().expect("write third tree"))
        .expect("read third tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    let head = repository
        .head()
        .expect("read HEAD")
        .peel_to_commit()
        .expect("peel HEAD");
    let third = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "history-three",
            &tree,
            &[&head],
        )
        .expect("commit third history")
        .to_string();
    let snapshot = session
        .refresh()
        .expect("refresh bound history after catalogue reorder");
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(first.as_str()));
    assert_eq!(snapshot.selected, selected);
    assert!(
        snapshot.sources.iter().any(|source| source.id == third),
        "refresh must reload the history catalogue, got {:?}",
        snapshot.sources
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate bound file after catalogue reorder")
        .expect("bound history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose reordered history session");
}

#[test]
fn live_history_commit_publishes_canonical_structure() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let structure = review_sessions::read_review_session_structure(&workspace, &session_id)
        .expect("read canonical structure")
        .expect("canonical structure exists after history commit");
    assert_eq!(structure.session_id, session_id);
    assert_eq!(structure.files.len(), 1);
    assert_eq!(structure.files[0].path, "tracked.txt");
    assert_eq!(structure.files[0].cl, first);
    session
        .close()
        .expect("dispose canonical structure session");
}

#[test]
fn live_history_commit_keeps_staged_selected_body_after_blob_removed() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .request_history_source(&first)
        .expect("stage advertised source");
    session
        .prepare_pending_history_source()
        .expect("prepare selected history body");
    let blob = Repository::open(&fixture.0)
        .expect("open fixture")
        .find_commit(Oid::from_str(&first).expect("parse first oid"))
        .expect("read first commit")
        .tree()
        .expect("read first tree")
        .get_path(Path::new("tracked.txt"))
        .expect("tracked blob")
        .id()
        .to_string();
    fs::remove_file(
        fixture
            .0
            .join(".git")
            .join("objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .expect("remove selected blob after prepare");
    session
        .commit_prepared_history_source()
        .expect("commit must use staged selected body");
    let snapshot = session.snapshot();
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate staged selected body")
        .expect("selected history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose staged-body session");
}

#[cfg(windows)]
#[test]
fn live_restore_prepare_keeps_history_when_working_set_body_fails() {
    use std::os::windows::fs::OpenOptionsExt;

    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind history source");
    assert!(
        session.select_file("tracked.txt", None),
        "select tracked history file"
    );
    let before_snapshot = session.snapshot();
    let session_id = before_snapshot
        .session_id
        .as_deref()
        .expect("bound session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let before_structure = review_sessions::read_review_session_structure(&workspace, session_id)
        .expect("read committed history structure")
        .expect("history structure");
    let session_dir = session.session_dir().expect("bound session directory");
    let structure_path = session_dir.join("structure.json");
    let before_structure_bytes = fs::read(&structure_path).expect("read history structure bytes");
    let worktree_lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.0.join("tracked.txt"))
        .expect("hold exclusive read lock on worktree file");
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let providers = soda_rs::review_providers::create_vdiff_providers(
        soda_rs::review_providers::ReviewProviderOptions::for_repository(
            &fixture.0, &fixture.0, worktree,
        ),
    );
    let manifest = providers.get_manifest().expect("read working-set manifest");
    let tracked = manifest
        .iter()
        .find(|record| {
            record.get("kind").and_then(|value| value.as_str()) == Some("file")
                && record.get("path").and_then(|value| value.as_str()) == Some("tracked.txt")
        })
        .expect("manifest file record for tracked.txt");
    let cl = tracked
        .get("cl")
        .and_then(|value| value.as_str())
        .unwrap_or("default");
    let calibration = providers.get_file("tracked.txt", cl);
    let calibration_result = format!("{calibration:?}");
    assert!(
        matches!(
            &calibration,
            Err(soda_rs::review_providers::ReviewProviderError::Failed(message))
                if message.contains("could not read worktree file ")
                    && message.contains("tracked.txt:")
                    && message.contains("(Io(")
                    && !message.contains("Io(NotFound)")
        ),
        "setup calibration failed: expected non-NotFound worktree IO error, observed {calibration_result}"
    );
    let restore_result = session.restore_history_working_set();
    drop(worktree_lock);
    let error = restore_result.expect_err("working-set body failure must abort restore");
    assert!(
        !error.to_string().is_empty(),
        "working-set body failure must be reported"
    );
    let after_snapshot = session.snapshot();
    assert_eq!(
        after_snapshot.bound_history_oid.as_deref(),
        Some(first.as_str()),
        "failed body preparation must preserve the committed history source"
    );
    assert_eq!(
        after_snapshot.session_id, before_snapshot.session_id,
        "failed restore must preserve the bound session owner"
    );
    assert_eq!(
        after_snapshot.binding_revision, before_snapshot.binding_revision,
        "failed restore must preserve the source binding revision"
    );
    assert_eq!(
        after_snapshot.inventory_revision, before_snapshot.inventory_revision,
        "failed restore must preserve the inventory revision"
    );
    let after_structure = review_sessions::read_review_session_structure(&workspace, session_id)
        .expect("read retained history structure")
        .expect("retained history structure");
    assert_eq!(
        after_structure, before_structure,
        "failed preparation must not replace canonical structure"
    );
    assert_eq!(
        fs::read(&structure_path).expect("read retained history structure bytes"),
        before_structure_bytes,
        "failed preparation must preserve canonical structure bytes"
    );
    let hydrated = session
        .hydrate_selected(after_snapshot.generation)
        .expect("hydrate selected history body")
        .expect("selected history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose failed-restore session");
}

#[test]
fn navigate_origin_fails_after_later_history_commit() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind first history source");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound session");
    let args = [
        "navigate",
        session_id.as_str(),
        "-f",
        "tracked.txt",
        "-l",
        "2",
    ]
    .map(str::to_owned);
    let accepted = soda_rs::review_command::run(&args, &fixture.0).expect("request navigation");
    assert_eq!(accepted["status"], "accepted");
    session
        .select_history_source(&head)
        .expect("commit later history source");
    session
        .apply_pending_navigation()
        .expect("reject navigation from older source")
        .expect("stale navigation produces an acknowledgement snapshot");
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            session
                .session_dir()
                .expect("bound session directory")
                .join("runtime")
                .join("command.json"),
        )
        .expect("read navigation acknowledgement"),
    )
    .expect("parse navigation acknowledgement");
    assert_eq!(
        command["status"], "failed",
        "navigation from the earlier source must fail after a later history commit: {command}"
    );
    session.close().expect("dispose stale-navigation session");
}

#[test]
fn live_history_hydrate_pinned_oid_after_head_moves() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("pin advertised full oid");
    let repository = Repository::open(&fixture.0).expect("open fixture");
    fs::write(fixture.0.join("orphan.txt"), "orphan\n").expect("write orphan file");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("orphan.txt"))
        .expect("add orphan file");
    index.write().expect("persist orphan index");
    let tree = repository
        .find_tree(index.write_tree().expect("write orphan tree"))
        .expect("read orphan tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    let orphan = repository
        .commit(None, &signature, &signature, "orphan-head", &tree, &[])
        .expect("create unreachable orphan commit");
    repository
        .set_head_detached(orphan)
        .expect("move HEAD to unreachable orphan");
    let snapshot = session
        .refresh()
        .expect("refresh pinned history after HEAD moved");
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(first.as_str()));
    assert_eq!(
        snapshot.source_identity,
        soda_rs::review_native_session::SourceIdentity::History { oid: first.clone() }
    );
    assert!(
        snapshot.sources.iter().all(|source| source.id != first),
        "detached pinned oid must remain the source identity when absent from the catalogue"
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate pinned oid independent of catalogue")
        .expect("pinned history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session
        .close()
        .expect("dispose pinned-after-head-move session");
}

#[test]
fn live_history_authorize_supersedes_prepared_a_when_b_queued_before_commit() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .request_history_source(&first)
        .expect("stage first source");
    session
        .prepare_pending_history_source()
        .expect("prepare first source");
    session
        .request_history_source(&head)
        .expect("queue head before authorize");
    session
        .authorize_pending_history_source()
        .expect("authorize queued head instead of prepared first");
    let snapshot = session.snapshot();
    assert_eq!(snapshot.bound_history_oid.as_deref(), Some(head.as_str()));
    assert_eq!(snapshot.pending_history_oid.as_deref(), None);
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate authorized head")
        .expect("head body");
    assert_eq!(hydrated["newContent"], "history-two\n");
    session
        .close()
        .expect("dispose superseded-before-commit session");
}

#[test]
fn live_history_stale_source_file_select_does_not_retarget() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind first history source");
    session
        .restore_history_working_set()
        .expect("restore working set after history bind");
    let snapshot = session.snapshot();
    let selected = snapshot.selected.clone().expect("working-set file");
    session
        .select_source_file(
            Some(&first),
            "tracked.txt",
            Some(&first),
            snapshot.generation,
        )
        .expect("stale source file command must settle");
    let after = session.snapshot();
    assert_eq!(after.bound_history_oid.as_deref(), None);
    assert_eq!(after.selected.as_ref(), Some(&selected));
    assert_eq!(after.error.as_deref(), None);
    session.close().expect("dispose stale source-file session");
}

#[test]
fn live_history_unspecified_source_does_not_coalesce_to_bound_pin() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&first)
        .expect("bind history source");
    let before = session.snapshot();
    let selected = before.selected.clone();
    let outcome = session
        .select_source_file_with_identity(
            soda_rs::review_native_session::SourceIdentity::Unspecified,
            "tracked.txt",
            Some(&first),
            before.binding_revision,
            before.inventory_revision,
            before.generation + 1,
        )
        .expect("unspecified source owner settles without retargeting");
    assert_eq!(
        outcome,
        soda_rs::review_native_session::SourceSelectionOutcome::Superseded
    );
    let after = session.snapshot();
    assert_eq!(after.source_identity, before.source_identity);
    assert_eq!(after.selected, selected);
    assert_eq!(after.generation, before.generation);
    session.close().expect("dispose unspecified-owner session");
}

use git2::Oid;

fn history_two_file_repo() -> (Fixture, String) {
    let root = std::env::temp_dir().join(format!("soda-native-history-two-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create two-file history fixture");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("alpha.txt"), "alpha-body\n").expect("write alpha");
    fs::write(root.join("beta.txt"), "beta-body\n").expect("write beta");
    let mut index = repository.index().expect("read index");
    index.add_path(Path::new("alpha.txt")).expect("add alpha");
    index.add_path(Path::new("beta.txt")).expect("add beta");
    index.write().expect("persist two-file index");
    let tree = repository
        .find_tree(index.write_tree().expect("write two-file tree"))
        .expect("read two-file tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    let oid = repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "two-files",
            &tree,
            &[],
        )
        .expect("commit two-file history");
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    (Fixture(root), oid.to_string())
}

#[test]
fn live_history_commit_keeps_prepared_second_selected_body_after_blob_removed() {
    let (fixture, oid) = history_two_file_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&oid)
        .expect("bind two-file history source");
    let generation = session.snapshot().generation;
    session
        .select_source_file(Some(&oid), "beta.txt", Some(&oid), generation)
        .expect("select second history file");
    assert_eq!(
        session
            .snapshot()
            .selected
            .as_ref()
            .map(|(path, _)| path.as_str()),
        Some("beta.txt")
    );
    session
        .request_history_source(&oid)
        .expect("re-stage bound source after second-file selection");
    session
        .prepare_pending_history_source()
        .expect("prepare selected second body");
    let blob = Repository::open(&fixture.0)
        .expect("open fixture")
        .find_commit(Oid::from_str(&oid).expect("parse oid"))
        .expect("read commit")
        .tree()
        .expect("read tree")
        .get_path(Path::new("beta.txt"))
        .expect("beta blob")
        .id()
        .to_string();
    fs::remove_file(
        fixture
            .0
            .join(".git")
            .join("objects")
            .join(&blob[..2])
            .join(&blob[2..]),
    )
    .expect("remove second-file blob after prepare");
    session
        .commit_prepared_history_source()
        .expect("commit must keep staged second body");
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.selected.as_ref().map(|(path, _)| path.as_str()),
        Some("beta.txt")
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate prepared second body")
        .expect("second history body");
    assert_eq!(hydrated["newContent"], "beta-body\n");
    session
        .close()
        .expect("dispose second-selected staged-body session");
}

#[test]
fn public_navigate_accepts_direct_commit_working_set() {
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), first.clone()])
        .expect("open live direct-commit working set");
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.source_identity,
        soda_rs::review_native_session::SourceIdentity::WorkingSet
    );
    let session_id = snapshot.session_id.clone().expect("bound session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let structure = review_sessions::read_review_session_structure(&workspace, &session_id)
        .expect("read structure")
        .expect("structure");
    let hex_cl = structure
        .files
        .iter()
        .any(|file| file.cl.len() == 40 && file.cl.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(
        hex_cl,
        "direct-commit working set must expose a 40-hex file CL: {structure:?}"
    );
    assert_eq!(
        structure.source_identity,
        Some(json!({ "kind": "workingSet" }))
    );
    let path = structure.files[0].path.clone();
    let args = ["navigate", session_id.as_str(), "-f", path.as_str()].map(str::to_owned);
    let accepted = soda_rs::review_command::run(&args, &fixture.0).expect("request navigation");
    assert_eq!(accepted["status"], "accepted");
    let applied = session
        .apply_pending_navigation()
        .expect("apply direct-commit navigation")
        .expect("navigation snapshot");
    assert_eq!(
        applied
            .selected
            .as_ref()
            .map(|(selected_path, _)| selected_path.as_str()),
        Some(path.as_str())
    );
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            session
                .session_dir()
                .expect("bound session directory")
                .join("runtime")
                .join("command.json"),
        )
        .expect("read navigation command"),
    )
    .expect("parse navigation command");
    assert_eq!(command["origin"]["sourceIdentity"]["kind"], "workingSet");
    assert_ne!(command["status"], "failed");
    session
        .close()
        .expect("dispose direct-commit navigation session");
}

#[test]
fn restore_keeps_selected_second_working_set_body() {
    let (fixture, oid) = history_two_file_repo();
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(fixture.0.join(".sd")), worktree);
    let repository = Repository::open(&fixture.0).expect("open fixture");
    let tree = repository
        .find_commit(Oid::from_str(&oid).expect("parse history oid"))
        .expect("read history commit")
        .tree()
        .expect("read history tree");
    for path in ["alpha.txt", "beta.txt"] {
        let have_rev = tree
            .get_path(Path::new(path))
            .expect("read committed blob")
            .id()
            .to_string();
        fs::write(fixture.0.join(path), format!("worktree-{path}\n"))
            .expect("write working-set body");
        store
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
            .expect("open working-set file");
    }
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    session
        .select_history_source(&oid)
        .expect("bind two-file history");
    let generation = session.snapshot().generation;
    session
        .select_source_file(Some(&oid), "beta.txt", Some(&oid), generation)
        .expect("select beta history file");
    session
        .restore_history_working_set()
        .expect("restore working set after beta selection");
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.selected.as_ref().map(|(path, _)| path.as_str()),
        Some("beta.txt")
    );
    let hydrated = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate restored beta body")
        .expect("beta working-set body");
    assert_eq!(hydrated["path"], "beta.txt");
    session
        .close()
        .expect("dispose restored second-selected session");
}

#[test]
fn same_source_refresh_rejects_stale_navigation_origin() {
    let (fixture, _) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-tree session");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound session");
    let args = ["navigate", session_id.as_str(), "-f", "tracked.txt"].map(str::to_owned);
    let accepted = soda_rs::review_command::run(&args, &fixture.0).expect("request navigation");
    assert_eq!(accepted["status"], "accepted");
    session.refresh().expect("refresh same working set");
    session
        .apply_pending_navigation()
        .expect("reject stale origin after refresh")
        .expect("stale navigation snapshot");
    let command: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            session
                .session_dir()
                .expect("bound session directory")
                .join("runtime")
                .join("command.json"),
        )
        .expect("read navigation acknowledgement"),
    )
    .expect("parse navigation acknowledgement");
    assert_eq!(
        command["status"], "failed",
        "same-source refresh must reject the earlier origin: {command}"
    );
    session.close().expect("dispose stale-refresh session");
}

fn empty_soda_workspace() -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-empty-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create empty fixture directory");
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
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize soda workspace");
    Fixture(root)
}

#[test]
fn por363_native_canonical_publication_is_complete_and_atomic() {
    review_sessions::begin_structure_publication_trace();
    let (fixture, first, _) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open live history session");
    let open_writes = review_sessions::take_structure_publications();
    assert_eq!(
        open_writes.len(),
        1,
        "open_live must publish one complete canonical structure: {open_writes:?}"
    );
    assert!(
        open_writes[0]["sourceIdentity"].is_object(),
        "open_live first write must include sourceIdentity: {}",
        open_writes[0]
    );
    assert!(
        open_writes[0]["bindingRevision"].as_u64().is_some(),
        "open_live first write must include bindingRevision: {}",
        open_writes[0]
    );
    assert!(
        open_writes[0]["inventoryRevision"].as_u64().is_some(),
        "open_live first write must include inventoryRevision: {}",
        open_writes[0]
    );
    session
        .select_history_source(&first)
        .expect("commit first history source");
    let commit_writes = review_sessions::take_structure_publications();
    assert_eq!(
        commit_writes.len(),
        1,
        "history commit must publish one complete canonical structure: {commit_writes:?}"
    );
    assert_eq!(
        commit_writes[0]["sourceIdentity"]["kind"], "history",
        "history commit must stamp history identity: {}",
        commit_writes[0]
    );
    assert!(
        commit_writes[0]["bindingRevision"].as_u64().is_some()
            && commit_writes[0]["inventoryRevision"].as_u64().is_some(),
        "history commit must stamp revisions: {}",
        commit_writes[0]
    );
    session
        .close()
        .expect("dispose atomic canonical publication session");
}

#[test]
fn por363_empty_native_inventory_rejects_unresolved_navigate_dest() {
    let fixture = empty_soda_workspace();
    let session = NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open empty native working-set session");
    assert!(
        session.snapshot().files.is_empty(),
        "empty native inventory must have no files"
    );
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound empty native session");
    let result = soda_rs::review_command::run(
        &["navigate", session_id.as_str(), "-f", "tracked.txt"].map(str::to_owned),
        &fixture.0,
    );
    match result {
        Ok(value) => panic!(
            "empty native must reject unresolved dest, not accept originless navigate: {value}"
        ),
        Err(error) => {
            let text = format!("{error:?}");
            assert!(
                text.contains("tracked.txt")
                    || text.contains("no open file")
                    || text.contains("empty"),
                "unresolved dest reject must name the dest: {text}"
            );
        }
    }
    session
        .close()
        .expect("dispose empty native navigation session");
}

#[test]
fn por363_partial_native_ownership_fails_navigate() {
    let fixture = empty_soda_workspace();
    let session = NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open native session for partial ownership");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound partial native session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let mut structure = review_sessions::read_review_session_structure(&workspace, &session_id)
        .expect("read canonical structure")
        .expect("canonical structure exists");
    structure.binding_revision = None;
    structure.inventory_revision = None;
    review_sessions::write_review_session_structure(&workspace, &session_id, &structure)
        .expect("write partial native ownership");
    let result = soda_rs::review_command::run(
        &["navigate", session_id.as_str(), "-f", "tracked.txt"].map(str::to_owned),
        &fixture.0,
    );
    match result {
        Ok(value) => {
            panic!("partial native ownership must fail explicitly, not legacy/originless: {value}")
        }
        Err(error) => {
            let text = format!("{error:?}");
            assert!(
                text.contains("native") || text.contains("binding") || text.contains("ownership"),
                "partial native failure must name native ownership: {text}"
            );
        }
    }
    session
        .close()
        .expect("dispose partial native ownership session");
}

#[test]
fn por363_malformed_native_identity_fails_navigate() {
    let fixture = empty_soda_workspace();
    let session = NativeReviewSession::open_live(&fixture.0, &[])
        .expect("open native session for malformed identity");
    let session_id = session
        .snapshot()
        .session_id
        .clone()
        .expect("bound malformed native session");
    let workspace = review_sessions::repo_workspace_dir(&fixture.0).expect("workspace");
    let mut structure = review_sessions::read_review_session_structure(&workspace, &session_id)
        .expect("read canonical structure")
        .expect("canonical structure exists");
    structure.source_identity = Some(json!("workingSet"));
    review_sessions::write_review_session_structure(&workspace, &session_id, &structure)
        .expect("write malformed native identity");
    let result = soda_rs::review_command::run(
        &["navigate", session_id.as_str(), "-f", "tracked.txt"].map(str::to_owned),
        &fixture.0,
    );
    match result {
        Ok(value) => {
            panic!("malformed native identity must fail explicitly, not legacy/originless: {value}")
        }
        Err(error) => {
            let text = format!("{error:?}");
            assert!(
                text.contains("native") || text.contains("identity") || text.contains("ownership"),
                "malformed native failure must name native ownership: {text}"
            );
        }
    }
    session
        .close()
        .expect("dispose malformed native identity session");
}

#[test]
fn por363_native_navigate_not_ready_before_canonical_binding() {
    let fixture = empty_soda_workspace();
    let session_id = format!("native-vdiff-{}", Uuid::new_v4());
    let now = "2026-01-01T00:00:00.000Z".to_owned();
    let mut runtime = ReviewSessionRuntimeInput::new(
        ReviewRuntimeKind::NativeViewer,
        std::process::id(),
        &now,
        &now,
    );
    runtime.capabilities.push("navigate".to_owned());
    review_sessions::try_bind_review_session(BindReviewSessionInput {
        session_id: session_id.clone(),
        surface: ReviewSessionSurface::Vdiff,
        cwd: fixture.0.clone(),
        repo_root_hint: Some(fixture.0.clone()),
        runtime,
        records: None,
        open_task_count: 0,
        title: Some("sd vdiff".to_owned()),
        now: Some(now.clone()),
        generated_at: Some(now),
    })
    .expect("bind native runtime before canonical structure")
    .expect("initialized workspace");
    let result = soda_rs::review_command::run(
        &["navigate", session_id.as_str(), "-f", "tracked.txt"].map(str::to_owned),
        &fixture.0,
    );
    match result {
        Ok(value) => {
            panic!("native navigate must not admit before complete canonical binding: {value}")
        }
        Err(error) => {
            let text = format!("{error:?}");
            assert!(
                text.contains("native")
                    || text.contains("ready")
                    || text.contains("binding")
                    || text.contains("canonical"),
                "unreadiness must name missing native binding: {text}"
            );
        }
    }
}

#[test]
fn native_assignment_refuses_changed_targets_and_reports_backend_failure() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, _) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open assignment session");
    let context = session
        .inspect_file_actions()
        .expect("inspect current target");
    assert_eq!(context.file, "tracked.txt");
    assert_eq!(context.changelist, "default");
    assert_eq!(context.new_content, "after\n");
    let target = NativeFileAction::Assign {
        changelist: "reviewed".to_owned(),
    };
    for changed in [
        soda_ui_contract::NativeActionContext {
            file: "other.txt".to_owned(),
            ..context.clone()
        },
        soda_ui_contract::NativeActionContext {
            changelist: "other".to_owned(),
            ..context.clone()
        },
        soda_ui_contract::NativeActionContext {
            revision: "outdated".to_owned(),
            ..context.clone()
        },
    ] {
        assert!(matches!(
            session.apply_file_action(&changed, target.clone()),
            NativeActionResult::Refused(message) if message.contains("target changed")
        ));
    }
    let failure = session.apply_file_action(
        &context,
        NativeFileAction::Assign {
            changelist: "../invalid".to_owned(),
        },
    );
    assert!(
        matches!(&failure, NativeActionResult::Failed(message) if message.contains("changelist")),
        "backend validation must be an explicit failure: {failure:?}"
    );
    fs::write(fixture.0.join("tracked.txt"), "external update\n").expect("change reviewed body");
    let stale = session.apply_file_action(&context, target);
    assert!(
        matches!(&stale, NativeActionResult::Refused(message) if message.contains("changed")),
        "changed filesystem body must require new confirmation: {stale:?}"
    );
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("read current file"),
        b"external update\n"
    );
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("read worktree");
    let store = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        status["summary"]["worktree"].as_str().expect("worktree"),
    );
    let state = store
        .read("2026-10-15T00:00:00.000Z")
        .expect("current ownership");
    assert_eq!(
        state.changelists["default"].files[0].workspace_path,
        "tracked.txt"
    );
}

#[test]
fn native_assignment_keeps_captured_and_commit_sources_read_only() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, head) = live_repo();
    let live = NativeReviewSession::open_live(&fixture.0, &[]).expect("open writable source");
    let context = live
        .inspect_file_actions()
        .expect("current assignment context");
    let captured = NativeReviewSession::captured(vec![json!({
        "kind": "file", "path": "tracked.txt", "cl": "default", "action": "edit",
        "oldContent": "before\n", "newContent": "after\n"
    })]);
    let commit = NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), head])
        .expect("open read-only commit");
    for mut source in [captured, commit] {
        let error = source
            .inspect_file_actions()
            .expect_err("read-only action inspection");
        assert!(error.to_string().contains("read-only"), "{error}");
        let result = source.apply_file_action(
            &context,
            NativeFileAction::Assign {
                changelist: "reviewed".to_owned(),
            },
        );
        assert!(
            matches!(&result, NativeActionResult::Refused(message) if message.contains("read-only")),
            "read-only sources must give an explicit refusal: {result:?}"
        );
    }
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("current file"),
        b"after\n"
    );
    assert_eq!(
        live.inspect_file_actions()
            .expect("writable ownership")
            .changelist,
        "default"
    );
}

#[test]
fn native_changelist_actions_require_current_membership_confirmation() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live CL source");
    let context = session
        .inspect_file_actions()
        .expect("original CL confirmation");
    assert_eq!(context.changelist_files, ["tracked.txt"]);
    let status = soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("worktree");
    let store = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        status["summary"]["worktree"]
            .as_str()
            .expect("worktree name"),
    );
    fs::write(fixture.0.join("other.txt"), "other\n").expect("new CL member");
    store
        .open_file(
            "default",
            OpenedFile {
                workspace_path: "other.txt".to_owned(),
                depot_path: "//depot/other.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: String::new(),
                opened_at: "2026-10-15T00:00:00.000Z".to_owned(),
                auto: None,
            },
            "2026-10-15T00:00:00.000Z",
        )
        .expect("add pending member");
    for action in [
        NativeFileAction::RevertChangelist,
        NativeFileAction::SubmitChangelist,
    ] {
        let result = session.apply_file_action(&context, action);
        assert!(
            matches!(&result, NativeActionResult::Refused(message) if message.contains("target changed")),
            "{result:?}"
        );
    }
    let mut current = session
        .inspect_file_actions()
        .expect("fresh CL membership")
        .changelist_files;
    current.sort();
    assert_eq!(current, ["other.txt", "tracked.txt"]);
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("original file"),
        b"after\n"
    );
    assert_eq!(
        fs::read(fixture.0.join("other.txt")).expect("new member"),
        b"other\n"
    );
}

#[test]
fn native_merge_actions_require_exact_reference_chunk_and_conflict_revision() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, head) = live_repo();
    let status = soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("worktree");
    let path = WorkspacePaths::new(fixture.0.join(".sd")).conflicts_path(
        status["summary"]["worktree"]
            .as_str()
            .expect("worktree name"),
    );
    fs::create_dir_all(path.parent().expect("conflict parent")).expect("conflict directory");
    let mut conflicts = json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"origin":"branch-divergence",
        "createdAt":"2026-10-15T00:00:00.000Z",
        "base":"YmVmb3JlCg==","ours":"cmVzb2x2ZWQK","theirs":"aW5jb21pbmcK",
        "baseMode":"100644","oursMode":"100644","theirsMode":"100644",
        "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }]});
    fs::write(&path, conflicts.to_string()).expect("canonical merge");
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live merge source");
    let context = session
        .inspect_file_actions()
        .expect("current merge context");
    let id = soda_rs::conflicts::conflict_chunk_id(
        Some(b"before\n"),
        Some(b"resolved\n"),
        Some(b"incoming\n"),
    );
    assert_eq!(context.merge_chunks[0].id, id);
    assert_eq!(
        context
            .merge_references
            .iter()
            .map(|side| side.reference.as_str())
            .collect::<Vec<_>>(),
        ["refs/heads/main", "refs/heads/topic", "base"]
    );
    for action in [
        NativeFileAction::ResolveFile {
            reference: "wrong-reference".to_owned(),
        },
        NativeFileAction::ResolveChunk {
            reference: "refs/heads/main".to_owned(),
            chunk: "wrong-chunk".to_owned(),
        },
        NativeFileAction::Revert,
    ] {
        assert!(matches!(
            session.apply_file_action(&context, action),
            NativeActionResult::Refused(_)
        ));
    }
    let mut captured = NativeReviewSession::captured(vec![
        json!({"kind":"file","path":"tracked.txt","oldContent":"before\n","newContent":"after\n"}),
    ]);
    let mut commit = NativeReviewSession::open_live(&fixture.0, &["-c".to_owned(), head])
        .expect("commit source");
    for source in [&mut captured, &mut commit] {
        for action in [
            NativeFileAction::ResolveFile {
                reference: "refs/heads/main".to_owned(),
            },
            NativeFileAction::ResolveChunk {
                reference: "refs/heads/topic".to_owned(),
                chunk: id.clone(),
            },
        ] {
            assert!(
                matches!(source.apply_file_action(&context, action), NativeActionResult::Refused(message) if message.contains("read-only"))
            );
        }
    }
    conflicts["conflicts"][0]["currentRef"]["commit"] =
        json!("cccccccccccccccccccccccccccccccccccccccc");
    fs::write(&path, conflicts.to_string()).expect("replace only stored reference revision");
    for action in [
        NativeFileAction::ResolveFile {
            reference: "refs/heads/main".to_owned(),
        },
        NativeFileAction::ResolveChunk {
            reference: "refs/heads/topic".to_owned(),
            chunk: id,
        },
    ] {
        let result = session.apply_file_action(&context, action);
        assert!(
            matches!(&result, NativeActionResult::Refused(message) if message.contains("target changed")),
            "{result:?}"
        );
    }
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("unmodified result"),
        b"after\n"
    );
    assert_eq!(
        fs::read_to_string(&path).expect("current conflict"),
        conflicts.to_string()
    );
}

#[test]
fn native_action_reports_applied_mutation_when_canonical_refresh_fails() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live action source");
    let context = session
        .inspect_file_actions()
        .expect("current confirmation");
    let structure = session
        .session_dir()
        .expect("owned session")
        .join("structure.json");
    fs::remove_file(&structure).expect("remove owned structure");
    fs::create_dir(&structure).expect("block canonical file publication with an owned directory");
    let result = session.apply_file_action(
        &context,
        NativeFileAction::Assign {
            changelist: "refresh-failure".to_owned(),
        },
    );
    assert!(
        matches!(&result, NativeActionResult::AppliedRefreshError(message) if message.contains("assignment") && message.contains("refresh failed")),
        "{result:?}"
    );
    let status = soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("actual state");
    let state = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        status["summary"]["worktree"].as_str().expect("worktree"),
    )
    .read("2026-10-15T00:00:00.000Z")
    .expect("persistent ownership");
    assert_eq!(
        state.changelists["refresh-failure"].files[0].workspace_path,
        "tracked.txt"
    );
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("assigned bytes"),
        b"after\n"
    );
}

#[test]
fn native_note_revalidates_the_actual_body_before_journal_mutation() {
    use soda_rs::task_journal::threads::{list_review_tasks, ListReviewTasksInput};
    use soda_ui_contract::NativeContextAction;
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live context");
    session
        .prepare_initial_presentation()
        .expect("accepted initial body");
    session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::PostNote {
                body: "Confirmed original snapshot.".to_owned(),
                line: None,
            },
        )
        .expect("first actual note");
    fs::write(
        fixture.0.join("tracked.txt"),
        "changed-before-watch-adoption\n",
    )
    .expect("external edit");
    let refusal = session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::PostNote {
                body: "Stale snapshot note.".to_owned(),
                line: None,
            },
        )
        .expect_err("changed actual bytes must refuse the stale note");
    assert!(refusal.to_string().contains("body changed"), "{refusal}");
    let tasks = list_review_tasks(ListReviewTasksInput {
        workspace_dir: review_sessions::repo_workspace_dir(&fixture.0).expect("workspace"),
        session_id: session.snapshot().session_id.expect("session"),
        state: None,
    })
    .expect("actual journal after refusal");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].messages[0].body, "Confirmed original snapshot.");
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("actual source"),
        b"changed-before-watch-adoption\n"
    );
}

fn phase3_agent_request(
    shown: &serde_json::Value,
    operation: soda_ui_contract::NativeAgentOperation,
    line: Option<u64>,
) -> soda_ui_contract::NativeAgentRequest {
    soda_ui_contract::NativeAgentRequest {
        target: soda_ui_contract::NativeAgentTarget {
            file: shown["fileId"].as_str().expect("exact file ID").to_owned(),
            source_id: Some(shown["sourceId"].as_str().expect("source").to_owned()),
            generation: Some(shown["generation"].as_str().expect("generation").to_owned()),
            line,
            hunk_id: None,
        },
        operation,
    }
}

#[test]
fn native_canonical_navigation_keeps_overlapping_changelist_identity() {
    let (fixture, _) = live_repo();
    let status = soda_rs::status::run(&["--summary".to_owned()], &fixture.0).expect("worktree");
    let store = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        status["summary"]["worktree"]
            .as_str()
            .expect("worktree name"),
    );
    store
        .create_changelist("reviewed", "reviewed", "2026-01-01T00:00:00.000Z")
        .expect("second membership");
    store
        .with_pending_lock("2026-01-01T00:00:00.000Z", |state| {
            let file = state.changelists["default"].files[0].clone();
            state
                .changelists
                .get_mut("reviewed")
                .expect("second changelist")
                .files
                .push(file);
            Ok(())
        })
        .expect("inherited overlapping membership fixture");
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live session");
    session
        .prepare_initial_presentation()
        .expect("accepted body");
    let shown = session
        .focused_file("reviewed\ntracked.txt", None)
        .expect("exact membership");
    let request = phase3_agent_request(
        &shown,
        soda_ui_contract::NativeAgentOperation::Navigate {
            command_id: Uuid::new_v4().to_string(),
            actor: "phase3-agent".to_owned(),
        },
        None,
    );
    session
        .agent_request(request)
        .expect("accepted exact target");
    session
        .apply_pending_navigation()
        .expect("apply target")
        .expect("navigation snapshot");
    assert_eq!(
        session.snapshot().selected,
        Some(("tracked.txt".to_owned(), "reviewed".to_owned()))
    );
}

#[test]
fn native_guarded_note_checks_the_exact_source_line_range() {
    use soda_rs::task_journal::threads::{list_review_tasks, ListReviewTasksInput};
    use soda_ui_contract::NativeAgentOperation;
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live session");
    session
        .prepare_initial_presentation()
        .expect("accepted body");
    let shown = session.focused_file("tracked.txt", None).expect("source");
    session
        .agent_request(phase3_agent_request(
            &shown,
            NativeAgentOperation::Note {
                body: "The actual first source line.".to_owned(),
                thread: None,
                actor: None,
            },
            Some(1),
        ))
        .expect("actual source anchor");
    let error = session
        .agent_request(phase3_agent_request(
            &shown,
            NativeAgentOperation::Note {
                body: "Outside this source.".to_owned(),
                thread: None,
                actor: None,
            },
            Some(2),
        ))
        .expect_err("out-of-source line");
    assert!(
        error.to_string().contains("outside the exact source"),
        "{error}"
    );
    let tasks = list_review_tasks(ListReviewTasksInput {
        workspace_dir: review_sessions::repo_workspace_dir(&fixture.0).expect("workspace"),
        session_id: session.snapshot().session_id.expect("session"),
        state: None,
    })
    .expect("actual journal");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].messages[0].body, "The actual first source line.");
    assert_eq!(tasks[0].anchor.as_ref().expect("anchor")["line"], 1);
}

#[test]
fn native_old_blame_reports_unavailable_for_an_unmatched_saved_base() {
    use soda_ui_contract::NativeContextAction;
    let (fixture, _) = live_repo();
    let repository = Repository::open(&fixture.0).expect("repository");
    let parent = repository
        .head()
        .expect("HEAD")
        .peel_to_commit()
        .expect("old HEAD");
    fs::write(fixture.0.join("tracked.txt"), "different-head\n").expect("next committed content");
    let mut index = repository.index().expect("index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("stage fixture");
    index.write().expect("persist index");
    let tree = repository
        .find_tree(index.write_tree().expect("tree"))
        .expect("next tree");
    let author = Signature::now("Later Author", "later@example.invalid").expect("author");
    repository
        .commit(
            Some("HEAD"),
            &author,
            &author,
            "later HEAD",
            &tree,
            &[&parent],
        )
        .expect("move HEAD");
    fs::write(fixture.0.join("tracked.txt"), "after\n").expect("restore worktree content");
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("saved opened base");
    session
        .prepare_initial_presentation()
        .expect("accepted source");
    let error = session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::Blame { old: true },
        )
        .expect_err("unmatched committed provenance is explicit");
    assert!(
        error
            .to_string()
            .contains("opened base attribution is unavailable"),
        "{error}"
    );
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("actual worktree"),
        b"after\n"
    );
}

fn continuous_two_file_repo() -> Fixture {
    let root = std::env::temp_dir().join(format!("soda-native-continuous-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create continuous fixture directory");
    let repository = Repository::init(&root).expect("initialize continuous fixture repository");
    for (path, content) in [("alpha.txt", "base-alpha\n"), ("beta.txt", "base-beta\n")] {
        fs::write(root.join(path), content).expect("write committed source");
    }
    let mut index = repository.index().expect("read continuous fixture index");
    for path in ["alpha.txt", "beta.txt"] {
        index
            .add_path(Path::new(path))
            .expect("add committed source");
    }
    index.write().expect("persist continuous fixture index");
    let tree = repository
        .find_tree(index.write_tree().expect("write continuous fixture tree"))
        .expect("read continuous fixture tree");
    let signature =
        Signature::now("Review Test", "review@example.invalid").expect("create signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "continuous baseline",
            &tree,
            &[],
        )
        .expect("commit continuous fixture");
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize continuous fixture workspace");
    let status =
        soda_rs::status::run(&["--summary".to_owned()], &root).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let store = WorkspaceStore::new(WorkspacePaths::new(root.join(".sd")), worktree);
    for (path, content) in [
        ("alpha.txt", "work-alpha\n"),
        ("beta.txt", "work-beta-old\n"),
    ] {
        let have_rev = tree
            .get_path(Path::new(path))
            .expect("read baseline blob")
            .id()
            .to_string();
        fs::write(root.join(path), content).expect("write working-set source");
        store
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
            .expect("open continuous working-set source");
    }
    Fixture(root)
}

#[test]
fn continuous_file_hydration_loads_exact_offscreen_identity_without_selection_mutation() {
    let fixture = continuous_two_file_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    session
        .prepare_initial_presentation()
        .expect("prepare accepted selected body");
    let before = session.snapshot();
    let (content_generation, body) = session
        .hydrate_file_with_identity(
            "beta.txt",
            "default",
            &before.source_identity,
            before.binding_revision,
            before.inventory_revision,
            None,
        )
        .expect("hydrate exact offscreen file identity");
    let after = session.snapshot();
    session
        .close()
        .expect("dispose continuous working-set session");
    assert_eq!(
        (
            before.selected,
            before
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<Vec<_>>(),
            body["path"].as_str(),
            body["newContent"].as_str(),
            content_generation,
            after.selected,
            after.generation,
            after.live.generation,
        ),
        (
            Some(("alpha.txt".to_owned(), "default".to_owned())),
            vec!["alpha.txt", "beta.txt"],
            Some("beta.txt"),
            Some("work-beta-old\n"),
            before.live.generation,
            Some(("alpha.txt".to_owned(), "default".to_owned())),
            before.generation,
            before.live.generation,
        ),
        "exact offscreen beta hydration preserves the alpha action target and both generations"
    );
}

#[test]
fn continuous_file_hydration_preserves_working_set_cl_stream_history_and_commit_sources() {
    let (cl_fixture, _) = live_repo_open("reviewed");
    let cl_session = NativeReviewSession::open_live(&cl_fixture.0, &["reviewed".to_owned()])
        .expect("open named changelist source");
    let cl_before = cl_session.snapshot();
    let (_, cl_body) = cl_session
        .hydrate_file_with_identity(
            "tracked.txt",
            "reviewed",
            &cl_before.source_identity,
            cl_before.binding_revision,
            cl_before.inventory_revision,
            None,
        )
        .expect("hydrate exact named changelist identity");
    assert_eq!(cl_body["newContent"], "after\n");
    assert_eq!(cl_session.snapshot().selected, cl_before.selected);
    assert_eq!(cl_session.snapshot().generation, cl_before.generation);
    cl_session.close().expect("dispose changelist source");

    let (stream_fixture, _) = live_repo();
    let stream_session =
        NativeReviewSession::open_live(&stream_fixture.0, &["-s".to_owned(), "default".to_owned()])
            .expect("open stream source");
    let stream_before = stream_session.snapshot();
    let stream_file = stream_before
        .files
        .iter()
        .find(|file| file.path == "tracked.txt")
        .expect("stream file identity");
    let (_, stream_body) = stream_session
        .hydrate_file_with_identity(
            &stream_file.path,
            &stream_file.cl,
            &stream_before.source_identity,
            stream_before.binding_revision,
            stream_before.inventory_revision,
            None,
        )
        .expect("hydrate exact stream identity");
    assert_eq!(stream_body["newContent"], "after\n");
    assert_eq!(stream_session.snapshot().selected, stream_before.selected);
    assert_eq!(
        stream_session.snapshot().generation,
        stream_before.generation
    );
    stream_session.close().expect("dispose stream source");

    let (history_fixture, history_oid, _) = history_source_repo();
    let mut history_session =
        NativeReviewSession::open_live(&history_fixture.0, &["...".to_owned()])
            .expect("open history selector");
    history_session
        .select_history_source(&history_oid)
        .expect("bind pinned history source");
    let history_before = history_session.snapshot();
    let (_, history_body) = history_session
        .hydrate_file_with_identity(
            "tracked.txt",
            &history_oid,
            &history_before.source_identity,
            history_before.binding_revision,
            history_before.inventory_revision,
            None,
        )
        .expect("hydrate exact pinned-history identity");
    assert_eq!(history_body["newContent"], "history-one\n");
    assert_eq!(history_session.snapshot().selected, history_before.selected);
    assert_eq!(
        history_session.snapshot().generation,
        history_before.generation
    );
    history_session
        .close()
        .expect("dispose pinned history source");

    let commit_session =
        NativeReviewSession::open_live(&history_fixture.0, &["-c".to_owned(), history_oid])
            .expect("open direct commit preview");
    let commit_before = commit_session.snapshot();
    let commit_file = commit_before
        .files
        .first()
        .expect("direct commit file identity");
    let (_, commit_body) = commit_session
        .hydrate_file_with_identity(
            &commit_file.path,
            &commit_file.cl,
            &commit_before.source_identity,
            commit_before.binding_revision,
            commit_before.inventory_revision,
            None,
        )
        .expect("hydrate exact direct-commit identity");
    assert_eq!(commit_body["newContent"], "history-one\n");
    assert_eq!(commit_session.snapshot().selected, commit_before.selected);
    assert_eq!(
        commit_session.snapshot().generation,
        commit_before.generation
    );
    commit_session
        .close()
        .expect("dispose direct commit preview");
}

#[test]
fn continuous_file_hydration_rejects_old_a_owner_after_real_a_b_a_transitions() {
    let (fixture, first, head) = history_source_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &["...".to_owned()])
        .expect("open history selector");
    session
        .select_history_source(&first)
        .expect("bind history source A");
    let owner_a = session.snapshot();
    session
        .select_history_source(&head)
        .expect("transition to history source B");
    session
        .select_history_source(&first)
        .expect("transition back to history source A");
    let current_a = session.snapshot();
    assert_eq!(current_a.source_identity, owner_a.source_identity);
    assert_ne!(current_a.binding_revision, owner_a.binding_revision);
    assert_ne!(current_a.inventory_revision, owner_a.inventory_revision);
    let before_read = session.snapshot();
    let stale = session.hydrate_file_with_identity(
        "tracked.txt",
        &first,
        &owner_a.source_identity,
        owner_a.binding_revision,
        owner_a.inventory_revision,
        Some(owner_a.live.generation),
    );
    assert!(
        stale
            .expect_err("A/B/A must reject the first A owner's old revisions")
            .to_string()
            .contains("stale"),
        "A/B/A ownership rejection should be explicit"
    );
    let after_read = session.snapshot();
    assert_eq!(after_read.selected, before_read.selected);
    assert_eq!(after_read.generation, before_read.generation);
    session.close().expect("dispose A/B/A history session");
}

#[test]
fn continuous_file_hydration_rejects_old_live_generation_after_noop_selected_refresh() {
    let fixture = continuous_two_file_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    session
        .prepare_initial_presentation()
        .expect("prepare accepted selected body");
    let before = session.snapshot();
    let old_content_generation = before.live.generation;
    fs::write(fixture.0.join("beta.txt"), "work-beta-new\n")
        .expect("change only offscreen file body");
    session
        .prepare_refresh()
        .expect("prepare public source refresh");
    session
        .commit_prepared_refresh()
        .expect("commit public source refresh");
    let refreshed = session.snapshot();
    assert_eq!(refreshed.generation, before.generation);
    assert_eq!(refreshed.inventory_revision, before.inventory_revision);
    assert_eq!(refreshed.live.generation, old_content_generation + 1);
    assert_eq!(
        refreshed.selected.as_ref().map(|(path, _)| path.as_str()),
        Some("alpha.txt")
    );
    let stale = session.hydrate_file_with_identity(
        "beta.txt",
        "default",
        &refreshed.source_identity,
        refreshed.binding_revision,
        refreshed.inventory_revision,
        Some(old_content_generation),
    );
    assert!(
        stale
            .expect_err("old content generation must be refused after no-op refresh")
            .to_string()
            .contains("generation is stale"),
        "stale content owner should be explicitly refused"
    );
    let (content_generation, body) = session
        .hydrate_file_with_identity(
            "beta.txt",
            "default",
            &refreshed.source_identity,
            refreshed.binding_revision,
            refreshed.inventory_revision,
            None,
        )
        .expect("new handshake should hydrate refreshed offscreen bytes");
    assert_eq!(content_generation, refreshed.live.generation);
    assert_eq!(body["path"], "beta.txt");
    assert_eq!(body["newContent"], "work-beta-new\n");
    let after = session.snapshot();
    assert_eq!(after.selected, refreshed.selected);
    assert_eq!(after.generation, refreshed.generation);
    session
        .close()
        .expect("dispose refreshed continuous session");
}

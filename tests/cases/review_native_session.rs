use std::fs;
use std::path::{Path, PathBuf};

use git2::{Repository, Signature};
use serde_json::json;
use soda_rs::review_live_watch::{ReviewLiveMode, ReviewLiveState};
use soda_rs::review_native_session::NativeReviewSession;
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
    live_repo_with_opened(Some(changelist))
}

fn live_repo_with_opened(changelist: Option<&str>) -> (Fixture, String) {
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
    let status = soda_rs::status::run(&["-s".to_owned()], &root).expect("read fixture worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name");
    let Some(changelist) = changelist else {
        return (Fixture(root), head);
    };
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
                moved_from: None,
            },
            "2026-01-01T00:00:00.000Z",
        )
        .expect("open pending working-set file");
    (Fixture(root), head)
}

#[test]
fn live_working_set_discovers_current_edits_without_opened_records() {
    for staged in [false, true] {
        let (fixture, _) = live_repo_with_opened(None);
        fs::write(fixture.0.join("added.txt"), "new file\n").expect("write added file");
        if staged {
            let repository = Repository::open(&fixture.0).expect("open fixture");
            let mut index = repository.index().expect("read index");
            for path in ["tracked.txt", "added.txt"] {
                index.add_path(Path::new(path)).expect("stage current edit");
            }
            index.write().expect("persist staged edits");
        }
        let mut session =
            NativeReviewSession::open_live(&fixture.0, &[]).expect("open fresh working set");
        let snapshot = session.snapshot();
        let mut paths = snapshot
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>();
        paths.sort_unstable();
        assert_eq!(
            paths,
            ["added.txt", "tracked.txt"],
            "current changes must appear without a prior mutating command; staged={staged}"
        );
        for (path, expected) in [("added.txt", "new file\n"), ("tracked.txt", "after\n")] {
            assert!(session.select_file(path, Some("default")));
            let body = session
                .hydrate_selected(snapshot.generation)
                .expect("hydrate discovered file")
                .expect("discovered file body");
            assert_eq!(body["newContent"], expected);
        }
        session.close().expect("close discovered working set");
    }
}

#[test]
fn current_stream_inventory_is_ready_before_unselected_commit_bodies() {
    let (fixture, _) = live_repo_with_opened(None);
    let repository = Repository::open(&fixture.0).expect("open fixture");
    let parent = repository
        .head()
        .expect("fixture HEAD")
        .peel_to_commit()
        .expect("fixture commit");
    let tracked = parent
        .tree()
        .expect("fixture tree")
        .get_path(Path::new("tracked.txt"))
        .expect("tracked blob")
        .id();
    let unavailable = git2::Oid::hash_object(git2::ObjectType::Blob, b"unavailable base")
        .expect("hash unavailable blob");
    // Write the tree directly to model a blob that has not been downloaded.
    let mut tree_bytes = Vec::new();
    for (path, oid) in [("tracked.txt", tracked), ("z-unavailable.txt", unavailable)] {
        tree_bytes.extend_from_slice(format!("100644 {path}\0").as_bytes());
        tree_bytes.extend_from_slice(oid.as_bytes());
    }
    let tree_oid = repository
        .odb()
        .expect("object database")
        .write(git2::ObjectType::Tree, &tree_bytes)
        .expect("write advertised tree");
    let tree = repository
        .find_tree(tree_oid)
        .expect("read advertised tree");
    let signature = Signature::now("Review Test", "review@example.invalid").expect("signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "advertise unavailable body",
            &tree,
            &[&parent],
        )
        .expect("commit advertised tree");
    fs::write(fixture.0.join("z-unavailable.txt"), "current second file\n")
        .expect("write current second file");

    let session = NativeReviewSession::open_live(&fixture.0, &[".".to_owned()])
        .expect("current-stream inventory must not require unrelated committed blobs");
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["tracked.txt", "z-unavailable.txt"]
    );
    let selected = session
        .hydrate_selected(snapshot.generation)
        .expect("hydrate selected current-stream file")
        .expect("selected current-stream body");
    assert_eq!(selected["newContent"], "after\n");
    session.close().expect("close current-stream session");
}

#[cfg(windows)]
#[test]
fn plain_vdiff_launch_reports_native_window_not_browser_worker() {
    let (fixture, _) = live_repo();
    let output =
        crate::support::native_cli::run_in_process_output(&fixture.0, &fixture.0, ["vdiff", "-w"]);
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
    let output = crate::support::native_cli::run_in_process_output(
        &fixture.0,
        &fixture.0,
        ["vdiff", "-o", "review.html"],
    );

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
    assert_eq!(snapshot.live.mode, ReviewLiveMode::On);
    assert_eq!(snapshot.live.state, ReviewLiveState::Live);
    assert!(
        snapshot
            .files
            .iter()
            .any(|file| file.path == "tracked.txt" && file.cl == "default" && !file.hydrated),
        "inventory must list the pending file without a hydrated body: {:?}",
        snapshot.files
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
    let status = soda_rs::status::run(&["-s".to_owned()], &root).expect("read fixture worktree");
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
                moved_from: None,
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
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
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
    session
        .select_history_source(&first)
        .expect("bind advertised full oid");
    session
        .restore_history_working_set()
        .expect("restore initial history working set");
    let snapshot = session.snapshot();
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
    let status = soda_rs::status::run(&["-s".to_owned()], &root).expect("read fixture worktree");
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
fn live_working_set_defers_history_catalogue() {
    let (fixture, _) = live_repo();
    let session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-set session");
    let snapshot = session.snapshot();
    assert!(
        snapshot.history_selector,
        "plain vdiff must expose the history picker"
    );
    assert!(
        snapshot.sources.is_empty(),
        "initial working-set readiness must not depend on the history catalogue"
    );
    session.close().expect("dispose working-set session");
}

#[test]
fn live_working_set_catalogue_updates_without_rebinding_source() {
    let (fixture, head) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-set session");
    let before = session.snapshot();

    assert!(
        session
            .refresh_history_catalogue()
            .expect("refresh deferred history catalogue"),
        "history catalogue must report a change"
    );

    let after = session.snapshot();
    assert!(
        after.sources.iter().any(|source| source.id == head),
        "deferred history catalogue must include HEAD"
    );
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.binding_revision, before.binding_revision);
    assert_eq!(after.inventory_revision, before.inventory_revision);
    assert_eq!(after.source_identity, before.source_identity);
    assert_eq!(after.selected, before.selected);
    assert_eq!(after.files, before.files);
    assert!(!after.loading);
    assert_eq!(after.error, None);
    session.close().expect("dispose working-set session");
}

#[test]
fn live_deferred_history_failure_preserves_working_set() {
    let (fixture, _) = live_repo();
    let mut session =
        NativeReviewSession::open_live(&fixture.0, &[]).expect("open live working-set session");
    let before = session.snapshot();
    let objects = fixture.0.join(".git").join("objects");
    let hidden = fixture.0.join(".git").join("objects-hidden");
    fs::rename(&objects, &hidden).expect("hide history objects");

    let error = session
        .refresh_history_catalogue()
        .expect_err("history object failure must be reported");
    assert!(
        !error.to_string().is_empty(),
        "history discovery failure must retain a diagnostic"
    );
    fs::rename(&hidden, &objects).expect("restore history objects");

    let after = session.snapshot();
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.binding_revision, before.binding_revision);
    assert_eq!(after.inventory_revision, before.inventory_revision);
    assert_eq!(after.source_identity, before.source_identity);
    assert_eq!(after.selected, before.selected);
    assert_eq!(after.files, before.files);
    assert_eq!(after.sources, before.sources);
    assert!(!after.loading);
    assert_eq!(after.error, None);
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
    let worktree_lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(fixture.0.join("tracked.txt"))
        .expect("hold exclusive read lock on worktree file");
    let status =
        soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("read fixture worktree");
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
        after_snapshot.binding_revision, before_snapshot.binding_revision,
        "failed restore must preserve the source binding revision"
    );
    assert_eq!(
        after_snapshot.inventory_revision, before_snapshot.inventory_revision,
        "failed restore must preserve the inventory revision"
    );
    let hydrated = session
        .hydrate_selected(after_snapshot.generation)
        .expect("hydrate selected history body")
        .expect("selected history body");
    assert_eq!(hydrated["newContent"], "history-one\n");
    session.close().expect("dispose failed-restore session");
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
fn restore_keeps_selected_second_working_set_body() {
    let (fixture, oid) = history_two_file_repo();
    let status =
        soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("read fixture worktree");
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
                    moved_from: None,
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
        files: vec![context.file.clone()],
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
            files: vec![context.file.clone()],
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
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("read worktree");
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
    })
    .as_object()
    .cloned()
    .expect("captured fixture must be a JSON object")]);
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
                files: vec![context.file.clone()],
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
fn native_assign_lists_all_pending_changelists_and_assigns_multiple_files() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, _) = live_repo();
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
    let store = WorkspaceStore::new(
        WorkspacePaths::new(fixture.0.join(".sd")),
        status["summary"]["worktree"]
            .as_str()
            .expect("worktree name"),
    );
    fs::write(fixture.0.join("second.txt"), "second\n").expect("write second file");
    store
        .open_file(
            "default",
            OpenedFile {
                workspace_path: "second.txt".to_owned(),
                depot_path: "//depot/second.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: String::new(),
                opened_at: "2026-10-15T00:00:00.000Z".to_owned(),
                auto: None,
                moved_from: None,
            },
            "2026-10-15T00:00:00.000Z",
        )
        .expect("open second file");
    store
        .create_changelist(
            "empty-target",
            "Ready for batch assign",
            "2026-10-15T00:00:01.000Z",
        )
        .expect("create empty existing changelist");

    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    let context = session.inspect_file_actions().expect("inspect context");
    assert!(
        context
            .available_changelists
            .contains(&"empty-target".to_owned()),
        "empty existing changelist must appear in dropdown list: {:?}",
        context.available_changelists
    );
    let paths: Vec<&str> = context
        .assignable_files
        .iter()
        .map(|entry| entry.path.as_str())
        .collect();
    assert!(paths.contains(&"tracked.txt"), "{paths:?}");
    assert!(paths.contains(&"second.txt"), "{paths:?}");

    let result = session.apply_file_action(
        &context,
        NativeFileAction::Assign {
            changelist: "empty-target".to_owned(),
            files: vec!["tracked.txt".to_owned(), "second.txt".to_owned()],
        },
    );
    assert!(
        matches!(&result, NativeActionResult::Applied(msg) if msg.contains("Assigned 2 files to [empty-target]")),
        "multi-file assign must succeed: {result:?}"
    );
    let state = store
        .read("2026-10-15T00:00:02.000Z")
        .expect("read updated pending state");
    let mut moved: Vec<&str> = state.changelists["empty-target"]
        .files
        .iter()
        .map(|file| file.workspace_path.as_str())
        .collect();
    moved.sort();
    assert_eq!(moved, ["second.txt", "tracked.txt"]);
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
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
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
                moved_from: None,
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
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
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
        json!({"kind":"file","path":"tracked.txt","oldContent":"before\n","newContent":"after\n"})
            .as_object()
            .cloned()
            .expect("captured fixture must be a JSON object"),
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
fn native_note_revalidates_the_actual_body_before_offline_mutation() {
    use soda_ui_contract::NativeContextAction;
    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live context");
    session
        .prepare_initial_presentation()
        .expect("accepted initial body");
    let first = session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::PostNote {
                body: "Confirmed original snapshot.".to_owned(),
                line: None,
            },
        )
        .expect("first actual note");
    assert_eq!(first.inline_threads.len(), 1);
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
    let view = session
        .review_context("before\n", "after\n", NativeContextAction::Notes)
        .expect("inspect offline store after refusal");
    assert_eq!(view.inline_threads.len(), 1);
    assert_eq!(
        view.inline_threads[0].messages[0].body,
        "Confirmed original snapshot."
    );
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("actual source"),
        b"changed-before-watch-adoption\n"
    );
    assert!(!fixture.0.join(".sd").join("review").exists());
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

#[test]
fn initial_selected_added_and_deleted_files_allow_action_inspection() {
    for is_add in [true, false] {
        let (fixture, _) = live_repo_with_opened(None);
        if is_add {
            fs::write(fixture.0.join("a_added.txt"), "added line\n").expect("write added file");
        } else {
            let repository = Repository::open(&fixture.0).expect("open repository");
            fs::write(fixture.0.join("a_deleted.txt"), "deleted line\n")
                .expect("write file to delete");
            let head = repository
                .head()
                .expect("read HEAD")
                .peel_to_commit()
                .expect("peel HEAD");
            let mut index = repository.index().expect("read index");
            index
                .add_path(Path::new("a_deleted.txt"))
                .expect("stage file to delete");
            index.write().expect("persist index");
            let tree = repository
                .find_tree(index.write_tree().expect("write tree"))
                .expect("find tree");
            let author = Signature::now("Review Test", "review@example.invalid").expect("author");
            repository
                .commit(
                    Some("HEAD"),
                    &author,
                    &author,
                    "add file before delete",
                    &tree,
                    &[&head],
                )
                .expect("commit file to delete");
            fs::remove_file(fixture.0.join("a_deleted.txt")).expect("delete tracked file");
        }

        let mut session = NativeReviewSession::open_live(&fixture.0, &[])
            .expect("open live session with initial add or delete");
        session
            .prepare_initial_presentation()
            .expect("prepare initial body");
        let context = session
            .inspect_file_actions()
            .expect("initial selected add/delete file must pass action inspection");
        if is_add {
            assert_eq!(context.file, "a_added.txt");
            assert_eq!(context.old_content, "");
            assert_eq!(context.new_content, "added line\n");
        } else {
            assert_eq!(context.file, "a_deleted.txt");
            assert_eq!(context.old_content, "deleted line\n");
            assert_eq!(context.new_content, "");
        }
    }
}

#[test]
fn copy_all_notes_exports_unresolved_threads_offline_without_creating_session_files() {
    use soda_ui_contract::NativeContextAction;

    let (fixture, _) = live_repo();
    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live context");
    session
        .prepare_initial_presentation()
        .expect("accepted initial body");

    let first = session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::PostNote {
                body: "Keep this unresolved note.".to_owned(),
                line: Some(1),
            },
        )
        .expect("post unresolved note");
    assert_eq!(first.threads.len(), 1);
    let active_id = first.threads[0].0.clone();

    let second = session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::PostNote {
                body: "Resolve this note before export.".to_owned(),
                line: Some(1),
            },
        )
        .expect("post second note");
    assert_eq!(second.threads.len(), 2);
    let closed_id = second
        .threads
        .iter()
        .find(|(id, _)| *id != active_id)
        .expect("second thread id")
        .0
        .clone();

    session
        .review_context(
            "before\n",
            "after\n",
            NativeContextAction::ResolveThread {
                thread: closed_id.clone(),
                message: Some("handled".to_owned()),
            },
        )
        .expect("human resolves second thread");

    let view = session
        .review_context("before\n", "after\n", NativeContextAction::CopyAllNotes)
        .expect("copy all notes succeeds");
    let clipboard = view.clipboard_text.expect("clipboard markdown populated");
    assert_eq!(
        clipboard,
        "```diff\n+++ b/tracked.txt\n@@ +1 @@\n+after\n```\nKeep this unresolved note.\n"
    );
    assert_eq!(view.threads.len(), 2, "panel thread choices stay intact");
    assert_eq!(view.open_note_count, 1);
    assert!(
        !fixture.0.join(".sd").join("review").exists(),
        "offline review must not create .sd/review"
    );
}

#[test]
fn range_comments_support_deleted_old_lines_and_human_completion_controls_enforce_freshness() {
    use soda_ui_contract::{NativeContextAction, NativeNoteRange, NativeNoteSide};

    let root = std::env::temp_dir().join(format!("soda-native-range-{}", Uuid::new_v4()));
    let fixture = Fixture(root.clone());
    fs::create_dir_all(&root).expect("create fixture dir");
    let old_text = "before-1\nbefore-2\nbefore-3\n";
    let new_text = "after-1\nafter-2\n";
    let repository = Repository::init(&root).expect("init git repo");
    fs::write(root.join("tracked.txt"), old_text).expect("write multiline base");
    let mut index = repository.index().expect("index");
    index.add_path(Path::new("tracked.txt")).expect("add");
    index.write().expect("write index");
    let tree = repository
        .find_tree(index.write_tree().expect("write tree"))
        .expect("tree");
    let signature = Signature::now("Review Test", "review@example.invalid").expect("sig");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "multiline base",
            &tree,
            &[],
        )
        .expect("commit");
    workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z").expect("init soda");
    fs::write(root.join("tracked.txt"), new_text).expect("write multiline edit");

    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("open live session");
    session
        .prepare_initial_presentation()
        .expect("prepare initial body");

    // Post a deleted-line range comment on the old side (lines 2..=3).
    let posted_old = session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::PostRangeNote {
                body: "Explain why lines 2-3 were deleted.".to_owned(),
                range: NativeNoteRange {
                    side: NativeNoteSide::Old,
                    start_line: 2,
                    end_line: 3,
                },
            },
        )
        .expect("old-side deleted-line range note should succeed");
    assert_eq!(posted_old.threads.len(), 1);
    let old_thread_id = posted_old.threads[0].0.clone();

    // Post a multi-line range comment on the new side (lines 1..=2).
    let posted_new = session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::PostRangeNote {
                body: "Verify both new lines.".to_owned(),
                range: NativeNoteRange {
                    side: NativeNoteSide::New,
                    start_line: 1,
                    end_line: 2,
                },
            },
        )
        .expect("new-side range note should succeed");
    assert_eq!(posted_new.threads.len(), 2);
    let new_thread_id = posted_new
        .threads
        .iter()
        .find(|(id, _)| id != &old_thread_id)
        .expect("second thread")
        .0
        .clone();

    // Out-of-range line on new side (line 3 does not exist in new_text) must be rejected.
    assert!(session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::PostRangeNote {
                body: "invalid".to_owned(),
                range: NativeNoteRange {
                    side: NativeNoteSide::New,
                    start_line: 2,
                    end_line: 3,
                },
            },
        )
        .is_err());

    // CopyAllNotes exports the deleted-line range snippet cleanly with git diff markers.
    let copied = session
        .review_context(old_text, new_text, NativeContextAction::CopyAllNotes)
        .expect("copy all");
    let md = copied.clipboard_text.expect("clipboard markdown");
    assert!(
        md.contains("--- a/tracked.txt\n@@ -2,2 @@\n-before-2\n-before-3\n"),
        "{md}"
    );
    assert!(
        md.contains("+++ b/tracked.txt\n@@ +1,2 @@\n+after-1\n+after-2\n"),
        "{md}"
    );

    // Human resolves old_thread_id and abandons new_thread_id.
    let after_resolve = session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::ResolveThread {
                thread: old_thread_id.clone(),
                message: Some("checked manually".to_owned()),
            },
        )
        .expect("human resolve should succeed");
    assert_eq!(after_resolve.open_note_count, 1);

    let after_abandon = session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::AbandonThread {
                thread: new_thread_id.clone(),
                reason: Some("no longer relevant".to_owned()),
            },
        )
        .expect("human abandon should succeed");
    assert_eq!(after_abandon.open_note_count, 0);

    // Mutate file on disk without refreshing: source freshness guard must block posting.
    fs::write(fixture.0.join("tracked.txt"), "after-1\nafter-2-edited\n").expect("mutate file");
    let stale_err = session
        .review_context(
            old_text,
            new_text,
            NativeContextAction::PostRangeNote {
                body: "should fail stale".to_owned(),
                range: NativeNoteRange {
                    side: NativeNoteSide::New,
                    start_line: 1,
                    end_line: 1,
                },
            },
        )
        .expect_err("stale file body must block range comment write");
    assert!(
        stale_err.to_string().contains("body changed"),
        "{stale_err}"
    );
}

#[test]
fn staged_conflict_apply_writes_resolution_and_rejects_stale_or_incomplete_drafts() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};

    let (fixture, _) = live_repo();
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("worktree name");
    let paths = WorkspacePaths::new(fixture.0.join(".sd"));
    let conflict_path = paths.conflicts_path(worktree);
    fs::create_dir_all(conflict_path.parent().expect("conflict parent")).expect("conflict dir");
    let conflicts = json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"origin":"branch-divergence",
        "createdAt":"2026-10-15T00:00:00.000Z",
        "base":"YmVmb3JlCg==","ours":"cmVzb2x2ZWQK","theirs":"aW5jb21pbmcK",
        "baseMode":"100644","oursMode":"100644","theirsMode":"100644",
        "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }]});
    fs::write(&conflict_path, conflicts.to_string()).expect("write carried conflict");

    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live conflict");
    let context = session
        .inspect_file_actions()
        .expect("inspect conflict actions");
    let staged = context
        .staged_conflict
        .clone()
        .expect("staged_conflict populated for live conflict");
    assert!(staged.editable_utf8);
    assert_eq!(staged.line_ending, "LF");
    assert_eq!(staged.guard.expected_unresolved_chunks.len(), 1);
    let chunk_id = staged.guard.expected_unresolved_chunks[0].clone();

    // Incomplete chunk coverage must be refused without touching worktree or conflict store.
    let incomplete = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: staged.guard.clone(),
            resolved_bytes: Some(b"resolved\nincoming\n".to_vec()),
            resolved_chunks: Vec::new(),
            provenance: "staged-both-ours-first".to_owned(),
        },
    );
    assert!(
        matches!(&incomplete, NativeActionResult::Refused(msg) if msg.contains("incomplete")),
        "expected incomplete refusal, got {incomplete:?}"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("tracked.txt")).expect("worktree untouched"),
        "after\n"
    );

    // Stale guard must be refused.
    let mut stale_guard = staged.guard.clone();
    stale_guard.expected_worktree_sha256 = Some("0000".to_owned());
    let stale = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: stale_guard,
            resolved_bytes: Some(b"resolved\nincoming\n".to_vec()),
            resolved_chunks: vec![chunk_id.clone()],
            provenance: "staged-both-ours-first".to_owned(),
        },
    );
    assert!(
        matches!(&stale, NativeActionResult::Refused(msg) if msg.contains("stale")),
        "expected stale refusal, got {stale:?}"
    );

    // Valid take-both Apply writes worktree and clears conflict store.
    let applied = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: staged.guard.clone(),
            resolved_bytes: Some(b"resolved\nincoming\n".to_vec()),
            resolved_chunks: vec![chunk_id],
            provenance: "staged-both-ours-first".to_owned(),
        },
    );
    assert!(
        matches!(&applied, NativeActionResult::Applied(msg) if msg.contains("tracked.txt")),
        "expected Applied, got {applied:?}"
    );
    assert_eq!(
        fs::read_to_string(fixture.0.join("tracked.txt")).expect("resolved worktree"),
        "resolved\nincoming\n"
    );
    let remaining = soda_rs::conflicts::read_carried_conflicts(&conflict_path).expect("conflicts");
    assert!(
        remaining.is_empty(),
        "conflict should be cleared after Apply"
    );
}

#[test]
fn staged_manual_edit_preserves_utf8_bom_lf_and_rejects_conflict_markers() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};
    let (fixture, _) = live_repo();
    let status = soda_rs::status::run(&["-s".to_owned()], &fixture.0).expect("worktree");
    let worktree = status["summary"]["worktree"]
        .as_str()
        .expect("worktree name");
    let paths = WorkspacePaths::new(fixture.0.join(".sd"));
    let conflict_path = paths.conflicts_path(worktree);
    fs::create_dir_all(conflict_path.parent().expect("conflict parent")).expect("conflict dir");
    // UTF-8 BOM + LF on ours/base/theirs ("before\n", "ours\n", "theirs\n").
    let conflicts = json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"origin":"branch-divergence",
        "createdAt":"2026-10-15T00:00:00.000Z",
        "base":"77u/YmVmb3JlCg==","ours":"77u/b3Vycwo=","theirs":"77u/dGhlaXJzCg==",
        "baseMode":"100644","oursMode":"100644","theirsMode":"100644",
        "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }]});
    fs::write(&conflict_path, conflicts.to_string()).expect("write carried conflict");

    let mut session = NativeReviewSession::open_live(&fixture.0, &[]).expect("live conflict");
    let context = session
        .inspect_file_actions()
        .expect("inspect conflict actions");
    let staged = context
        .staged_conflict
        .clone()
        .expect("staged_conflict populated");
    assert!(staged.editable_utf8);
    assert!(staged.has_utf8_bom);
    assert_eq!(staged.line_ending, "LF");
    let chunk_id = staged.guard.expected_unresolved_chunks[0].clone();

    // Conflict markers in manual edit bytes must be refused before disk mutation.
    let marker_refusal = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: staged.guard.clone(),
            resolved_bytes: Some(
                b"\xEF\xBB\xBF<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\n".to_vec(),
            ),
            resolved_chunks: vec![chunk_id.clone()],
            provenance: "staged-manual-edit".to_owned(),
        },
    );
    assert!(
        matches!(&marker_refusal, NativeActionResult::Refused(msg) if msg.contains("conflict markers")),
        "expected conflict marker refusal, got {marker_refusal:?}"
    );

    // Valid UTF-8 BOM + LF manual edit writes exact bytes and clears conflict store.
    let manual_bytes = b"\xEF\xBB\xBFours + theirs \xE2\x9C\x93\n".to_vec();
    let applied = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: staged.guard.clone(),
            resolved_bytes: Some(manual_bytes.clone()),
            resolved_chunks: vec![chunk_id],
            provenance: "staged-manual-edit".to_owned(),
        },
    );
    assert!(
        matches!(&applied, NativeActionResult::Applied(msg) if msg.contains("tracked.txt")),
        "expected Applied, got {applied:?}"
    );
    assert_eq!(
        fs::read(fixture.0.join("tracked.txt")).expect("resolved bytes"),
        manual_bytes
    );
    let remaining = soda_rs::conflicts::read_carried_conflicts(&conflict_path).expect("conflicts");
    assert!(remaining.is_empty());

    // LF Ours + MIXED Theirs must report line_ending == "MIXED", and canonical
    // symlink side mode (120000) must disable editable_utf8.
    let mixed_conflicts = json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"origin":"branch-divergence",
        "createdAt":"2026-10-15T00:00:00.000Z",
        "base":"YmVmb3JlCg==","ours":"b3Vycwo=","theirs":"Y3JsZg0KbGYK",
        "baseMode":"100644","oursMode":"100644","theirsMode":"100644",
        "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }]});
    fs::write(&conflict_path, mixed_conflicts.to_string()).expect("write mixed conflict");
    let mixed_staged = soda_rs::resolve::inspect_staged_conflict(
        &fixture.0,
        &fixture.0.join(".sd"),
        worktree,
        "tracked.txt",
    )
    .expect("inspect mixed")
    .expect("mixed staged");
    assert_eq!(mixed_staged.line_ending, "MIXED");

    let symlink_conflicts = json!({"version":3,"conflicts":[{
        "path":"tracked.txt","cls":["default"],"origin":"branch-divergence",
        "createdAt":"2026-10-15T00:00:00.000Z",
        "base":"YmVmb3JlCg==","ours":"dGFyZ2V0","theirs":"b3RoZXI=",
        "baseMode":"100644","oursMode":"120000","theirsMode":"100644",
        "currentRef":{"ref":"refs/heads/main","name":"main","kind":"stream","location":"local","current":true,"commit":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},
        "otherRef":{"ref":"refs/heads/topic","name":"topic","kind":"stream","location":"local","current":false,"commit":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    }]});
    fs::write(&conflict_path, symlink_conflicts.to_string()).expect("write symlink conflict");
    let symlink_staged = soda_rs::resolve::inspect_staged_conflict(
        &fixture.0,
        &fixture.0.join(".sd"),
        worktree,
        "tracked.txt",
    )
    .expect("inspect symlink")
    .expect("symlink staged");
    assert!(!symlink_staged.editable_utf8);
    assert!(symlink_staged
        .non_utf8_reason
        .as_deref()
        .is_some_and(|r| r.contains("Symlink")));
}

#[test]
fn merge_transaction_controls_guard_continue_and_abort_through_core_merge() {
    use soda_ui_contract::{NativeActionResult, NativeFileAction};
    let setup_conflict_repo = || -> (Fixture, PathBuf) {
        let root = std::env::temp_dir().join(format!("soda-native-merge-tx-{}", Uuid::new_v4()));
        fs::create_dir_all(&root).expect("create fixture dir");
        let fixture = Fixture(root.clone());
        let submit_shared = |root: &Path, content: &str, msg: &str| {
            fs::write(root.join("shared.txt"), content).expect("write shared.txt");
            let out = soda_rs::render_at(root, ["submit", "-d", msg]);
            assert_eq!(out.exit_code, 0, "submit failed: {}", out.stdout);
        };
        let repo = Repository::init(&root).expect("init git repo");
        let mut cfg = repo.config().expect("git config");
        cfg.set_str("user.name", "Marcus Markiewicz").expect("name");
        cfg.set_str("user.email", "supermem613@example.com")
            .expect("email");
        cfg.set_bool("core.autocrlf", false).expect("autocrlf");
        drop(cfg);
        fs::write(root.join("shared.txt"), "base\n").expect("write base");
        let mut index = repo.index().expect("index");
        index.add_path(Path::new("shared.txt")).expect("add base");
        index.write().expect("persist index");
        let tree_oid = index.write_tree().expect("write tree");
        let tree = repo.find_tree(tree_oid).expect("find tree");
        let sig = Signature::now("Marcus Markiewicz", "supermem613@example.com").expect("sig");
        repo.commit(Some("HEAD"), &sig, &sig, "init", &tree, &[])
            .expect("init commit");
        drop(tree);
        drop(index);
        drop(repo);

        workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z").expect("sd init");
        soda_rs::stream::run(&["create".to_owned(), "topic".to_owned()], &root)
            .expect("create topic stream");
        soda_rs::stream::run(&["create".to_owned(), "feature".to_owned()], &root)
            .expect("create feature stream");
        soda_rs::stream::run(&["switch".to_owned(), "topic".to_owned()], &root)
            .expect("switch topic stream");
        submit_shared(&root, "theirs\n", "topic change");
        soda_rs::stream::run(&["switch".to_owned(), "feature".to_owned()], &root)
            .expect("switch feature");
        submit_shared(&root, "ours\n", "feature change");

        let merge_res = soda_rs::merge::run(&["topic".to_owned()], &root)
            .expect("merge returns conflict status");
        assert_eq!(merge_res[0]["status"], "conflicted");
        (fixture, root)
    };

    // 1. Guarded Continue through core merge transaction.
    let (_fixture1, repo_root) = setup_conflict_repo();

    let mut session = NativeReviewSession::open_live(&repo_root, &[]).expect("live conflict");
    let tx = session
        .merge_transaction()
        .expect("active merge transaction exposed");
    assert_eq!(tx.remaining_conflicts, 1);
    assert!(!tx.can_continue);

    // Wrong transaction ID must be refused.
    let stale_tx = session.apply_merge_transaction_action(NativeFileAction::ContinueMerge {
        transaction_id: "wrong-tx-id".to_owned(),
    });
    assert!(
        matches!(&stale_tx, NativeActionResult::Refused(msg) if msg.contains("transaction changed")),
        "expected stale tx refusal, got {stale_tx:?}"
    );

    // Continue while conflicts remain must be refused.
    let blocked_continue =
        session.apply_merge_transaction_action(NativeFileAction::ContinueMerge {
            transaction_id: tx.id.clone(),
        });
    assert!(
        matches!(&blocked_continue, NativeActionResult::Refused(msg) if msg.contains("unresolved conflict")),
        "expected conflict-blocked refusal, got {blocked_continue:?}"
    );

    // Resolve via staged Apply, then ContinueMerge succeeds through core merge transaction.
    let context = session
        .inspect_file_actions()
        .expect("inspect conflict actions");
    assert_eq!(
        context.merge_transaction.as_ref().map(|t| t.id.as_str()),
        Some(tx.id.as_str())
    );
    let staged = context.staged_conflict.clone().expect("staged conflict");
    let chunk_id = staged.guard.expected_unresolved_chunks[0].clone();
    let applied = session.apply_file_action(
        &context,
        NativeFileAction::ApplyStagedResolution {
            guard: staged.guard.clone(),
            resolved_bytes: Some(b"ours\ntheirs\n".to_vec()),
            resolved_chunks: vec![chunk_id],
            provenance: "staged-both-ours-first".to_owned(),
        },
    );
    assert!(
        matches!(&applied, NativeActionResult::Applied(_)),
        "{applied:?}"
    );

    let ready_tx = session
        .merge_transaction()
        .expect("tx still active awaiting continue");
    assert_eq!(ready_tx.remaining_conflicts, 0);
    assert!(ready_tx.can_continue);

    let continued = session.apply_merge_transaction_action(NativeFileAction::ContinueMerge {
        transaction_id: ready_tx.id,
    });
    assert!(
        matches!(&continued, NativeActionResult::Applied(msg) if msg.contains("Continued merge")),
        "expected Applied continue, got {continued:?}"
    );
    assert!(
        session.merge_transaction().is_none(),
        "transaction cleared after continue"
    );
    assert_eq!(
        fs::read_to_string(repo_root.join("shared.txt")).expect("continued file"),
        "ours\ntheirs\n"
    );

    // A merge that `sd sync` started must say in the viewer that nothing was pushed.
    assert!(
        matches!(&continued, NativeActionResult::Applied(msg) if !msg.contains("published")),
        "{continued:?}"
    );
    let (_synced, synced_root) = setup_conflict_repo();
    let resolved = soda_rs::render_at(&synced_root, ["resolve", "shared.txt", "-u"]);
    assert_eq!(resolved.exit_code, 0, "{}", resolved.stdout);
    let transaction_path = soda_rs::workspace_paths::WorkspacePaths::from_repo_root(&synced_root)
        .merge_transaction_path("main");
    let mut transaction: serde_json::Value =
        serde_json::from_slice(&fs::read(&transaction_path).expect("read transaction"))
            .expect("parse transaction");
    transaction["publishRemote"] = json!("origin");
    fs::write(&transaction_path, transaction.to_string()).expect("mark the merge as a sync");
    let mut synced = NativeReviewSession::open_live(&synced_root, &[]).expect("live sync merge");
    let transaction_id = synced.merge_transaction().expect("sync transaction").id;
    let finished =
        synced.apply_merge_transaction_action(NativeFileAction::ContinueMerge { transaction_id });
    assert!(
        matches!(&finished, NativeActionResult::Applied(msg)
            if msg.ends_with("The result is not published. Run 'sd push'.")),
        "{finished:?}"
    );

    // 2. Guarded Abort in an isolated conflict repo restores pre-merge file content.
    let (_fixture2, repo_root2) = setup_conflict_repo();
    let mut session2 = NativeReviewSession::open_live(&repo_root2, &[]).expect("live conflict 2");
    let tx2 = session2
        .merge_transaction()
        .expect("second active transaction");
    assert_eq!(tx2.remaining_conflicts, 1);

    let stale_abort = session2.apply_merge_transaction_action(NativeFileAction::AbortMerge {
        transaction_id: "wrong-tx-id".to_owned(),
    });
    assert!(
        matches!(&stale_abort, NativeActionResult::Refused(msg) if msg.contains("transaction changed")),
        "expected stale abort refusal, got {stale_abort:?}"
    );
    // Also prove the locked core entry points refuse a stale transaction ID directly,
    // preventing TOCTOU races if a transaction is aborted and restarted between inspect and lock.
    let locked_stale_continue = soda_rs::merge::run_continue_guarded(&repo_root2, "wrong-tx-id");
    assert!(
        matches!(&locked_stale_continue, Err(soda_rs::merge::MergeError::Invalid(msg)) if msg.contains("transaction changed")),
        "expected locked continue stale-tx refusal, got {locked_stale_continue:?}"
    );
    let locked_stale_abort = soda_rs::merge::run_abort_guarded(&repo_root2, "wrong-tx-id");
    assert!(
        matches!(&locked_stale_abort, Err(soda_rs::merge::MergeError::Invalid(msg)) if msg.contains("transaction changed")),
        "expected locked abort stale-tx refusal, got {locked_stale_abort:?}"
    );

    let aborted = session2.apply_merge_transaction_action(NativeFileAction::AbortMerge {
        transaction_id: tx2.id,
    });
    assert!(
        matches!(&aborted, NativeActionResult::Applied(msg) if msg.contains("Aborted merge")),
        "expected Applied abort, got {aborted:?}"
    );
    assert!(
        session2.merge_transaction().is_none(),
        "transaction cleared after abort"
    );
    assert_eq!(
        fs::read_to_string(repo_root2.join("shared.txt")).expect("restored file"),
        "ours\n"
    );
}

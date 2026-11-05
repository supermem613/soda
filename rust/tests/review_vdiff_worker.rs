use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use git2::{Repository, Signature};
use serde_json::Value;
use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use uuid::Uuid;

struct Worker(Child);

impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().expect("check worker").is_none() {
            self.0.kill().expect("stop worker on test failure");
            self.0.wait().expect("reap worker on test failure");
        }
    }
}

fn request(url: &str, method: &str, path: &str) -> (u16, String, String) {
    let authority = url
        .strip_prefix("http://")
        .expect("loopback URL")
        .split('/')
        .next()
        .expect("URL authority");
    let mut socket = TcpStream::connect(authority).expect("connect to worker");
    write!(
        socket,
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    )
    .expect("send HTTP request");
    let mut text = String::new();
    socket
        .read_to_string(&mut text)
        .expect("read HTTP response");
    let (headers, body) = text.split_once("\r\n\r\n").expect("HTTP response headers");
    let status = headers
        .lines()
        .next()
        .expect("HTTP status")
        .split_whitespace()
        .nth(1)
        .expect("HTTP status code")
        .parse()
        .expect("numeric status code");
    (status, headers.to_owned(), body.to_owned())
}

fn post_action(url: &str, path: &str, action: &Value) -> (u16, String) {
    let authority = url
        .strip_prefix("http://")
        .expect("loopback URL")
        .split('/')
        .next()
        .expect("URL authority");
    let body = action.to_string();
    let mut socket = TcpStream::connect(authority).expect("connect to review worker");
    write!(
        socket,
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("send review action");
    let mut text = String::new();
    socket
        .read_to_string(&mut text)
        .expect("read action response");
    let (headers, response) = text.split_once("\r\n\r\n").expect("HTTP response");
    let status = headers
        .lines()
        .next()
        .expect("HTTP status")
        .split_whitespace()
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    (status, response.to_owned())
}

fn fixture() -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("soda-vdiff-worker-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create fixture directory");
    let repository = Repository::init(&root).expect("initialize git repository");
    fs::write(root.join("tracked.txt"), "before\n").expect("write committed content");
    let mut index = repository.index().expect("read index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("stage fixture");
    index.write().expect("persist index");
    let tree = repository
        .find_tree(index.write_tree().expect("write tree"))
        .expect("read tree");
    let signature = Signature::now("Review Test", "review@example.invalid").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "before", &tree, &[])
        .expect("commit fixture");
    soda_rs::workspace_init::initialize(&root, "2026-01-01T00:00:00.000Z")
        .expect("initialize Soda workspace");
    fs::write(root.join("tracked.txt"), "after\n").expect("write worktree change");
    root
}

fn commit_worktree(root: &Path, message: &str) -> String {
    let repository = Repository::open(root).expect("open fixture repository");
    let mut index = repository.index().expect("read fixture index");
    index
        .add_path(Path::new("tracked.txt"))
        .expect("stage fixture worktree");
    index.write().expect("persist fixture index");
    let tree = repository
        .find_tree(index.write_tree().expect("write fixture tree"))
        .expect("read fixture tree");
    let parent = repository
        .head()
        .expect("read fixture HEAD")
        .peel_to_commit()
        .expect("read fixture parent");
    let signature = Signature::now("Review Test", "review@example.invalid").expect("signature");
    repository
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            message,
            &tree,
            &[&parent],
        )
        .expect("commit fixture worktree")
        .to_string()
}

fn launch_no_window(root: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .arg("vdiff")
        .args(args)
        .arg("-w")
        .current_dir(root)
        .output()
        .expect("launch source-selected VDiff");
    assert!(
        output.status.success(),
        "source-selected VDiff failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).expect("JSON source-selected launch")
}

fn opened_store(root: &Path) -> soda_rs::workspace_store::WorkspaceStore {
    let status = soda_rs::render_at(root, ["status"]);
    assert_eq!(status.exit_code, 0, "prepare opened worktree");
    let worktree = soda_rs::status::run(&["--summary".to_owned()], root)
        .expect("read fixture worktree")["summary"]["worktree"]
        .as_str()
        .expect("fixture worktree name")
        .to_owned();
    let store = soda_rs::workspace_store::WorkspaceStore::new(
        soda_rs::workspace_paths::WorkspacePaths::new(root.join(".sd")),
        worktree,
    );
    let repository = Repository::open(root).expect("open fixture repository");
    let have_rev = repository
        .head()
        .expect("read fixture HEAD")
        .peel_to_commit()
        .expect("read fixture commit")
        .tree()
        .expect("read fixture tree")
        .get_path(Path::new("tracked.txt"))
        .expect("read fixture blob")
        .id()
        .to_string();
    store
        .open_file(
            "default",
            soda_rs::sidecar::OpenedFile {
                workspace_path: "tracked.txt".to_owned(),
                depot_path: "//depot/tracked.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "2026-09-30T00:00:00.000Z".to_owned(),
                auto: None,
            },
            "2026-09-30T00:00:00.000Z",
        )
        .expect("open fixture file");
    store
}

fn launch_url(launch: &Value) -> (&str, &str) {
    let url = launch["data"][0]["url"].as_str().expect("worker URL");
    let (_, query) = url.split_once("/?").expect("token URL");
    (url, query)
}

fn shutdown_worker(url: &str, query: &str) {
    assert_eq!(request(url, "POST", &format!("/shutdown?{query}")).0, 200);
}

fn remove_dir_after_worker_shutdown(root: &Path) {
    // Process tests observed shutdown well under 0.5 s. Keep CI headroom while
    // polling the Windows directory handle instead of sleeping a fixed period.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match fs::remove_dir_all(root) {
            Ok(()) => return,
            Err(_) if Instant::now() < deadline => std::thread::yield_now(),
            Err(error) => panic!("remove source fixture after worker shutdown: {error}"),
        }
    }
}

#[test]
fn source_selector_pending_changelist_keeps_mutation_authority() {
    let root = fixture();
    {
        let store = opened_store(&root);
        store
            .assign_files(&["tracked.txt".to_owned()], "selected", "fixture")
            .expect("assign selected changelist");

        let launch = launch_no_window(&root, &["selected"]);
        let (url, query) = launch_url(&launch);
        let (status, _, body) = request(url, "GET", &format!("/data?{query}"));
        assert_eq!(status, 200, "pending changelist data: {body}");
        let data: Value = serde_json::from_str(&body).expect("pending source data");
        assert!(data["data"].as_array().unwrap().iter().any(|record| {
            record["kind"] == "meta"
                && record["sourceKind"] == "changelist"
                && record["sourceId"] == "selected"
        }));

        let action = serde_json::json!({
            "action": "assign",
            "cl": "reviewed",
            "files": ["tracked.txt"]
        });
        let (status, response) = post_action(url, &format!("/action?{query}"), &action);
        assert_eq!(status, 200, "pending source mutation: {response}");
        assert!(store
            .read("after browser mutation")
            .expect("read pending source mutation")
            .changelists["reviewed"]
            .files
            .iter()
            .any(|file| file.workspace_path == "tracked.txt"));
        shutdown_worker(url, query);
    };
    fs::remove_dir_all(root).expect("remove pending source fixture");
}

#[test]
fn source_selector_commit_is_read_only() {
    let root = fixture();
    {
        let store = opened_store(&root);
        let commit = Repository::open(&root)
            .expect("open commit fixture")
            .head()
            .expect("read commit fixture HEAD")
            .peel_to_commit()
            .expect("read commit fixture commit")
            .id()
            .to_string();
        let pending_before = fs::read(store.pending_path()).expect("read pending before commit");

        let launch = launch_no_window(&root, &["-c", &commit]);
        let (url, query) = launch_url(&launch);
        let (status, _, body) = request(url, "GET", &format!("/data?{query}"));
        assert_eq!(status, 200, "commit source data: {body}");
        let data: Value = serde_json::from_str(&body).expect("commit source data");
        assert!(
            data["data"].as_array().unwrap().iter().any(|record| {
                record["kind"] == "meta"
                    && record["sourceKind"] == "commit"
                    && record["sourceId"] == commit
            }),
            "commit source metadata: {data}"
        );

        let action = serde_json::json!({
            "action": "assign",
            "cl": "must-not-apply",
            "files": ["tracked.txt"]
        });
        let (status, response) = post_action(url, &format!("/action?{query}"), &action);
        assert_ne!(status, 200, "commit source mutated: {response}");
        assert!(
            response.contains("read-only"),
            "commit authority: {response}"
        );
        assert_eq!(
            fs::read(store.pending_path()).expect("read pending after commit"),
            pending_before
        );
        shutdown_worker(url, query);
    };
    fs::remove_dir_all(root).expect("remove commit source fixture");
}

#[test]
fn source_selector_stream_and_dot_are_read_only() {
    let root = fixture();
    {
        let store = opened_store(&root);
        let pending_before = fs::read(store.pending_path()).expect("read pending before stream");

        for args in [&["-s", "default"][..], &["."][..]] {
            let launch = launch_no_window(&root, args);
            let (url, query) = launch_url(&launch);
            let (status, _, body) = request(url, "GET", &format!("/data?{query}"));
            assert_eq!(status, 200, "stream source data: {body}");
            let data: Value = serde_json::from_str(&body).expect("stream source data");
            assert!(
                data["data"].as_array().unwrap().iter().any(|record| {
                    record["kind"] == "meta"
                        && record["sourceKind"] == "stream"
                        && record["sourceId"] == "default"
                }),
                "stream source metadata: {data}"
            );

            let action = serde_json::json!({
                "action": "assign",
                "cl": "must-not-apply",
                "files": ["tracked.txt"]
            });
            let (status, response) = post_action(url, &format!("/action?{query}"), &action);
            assert_ne!(status, 200, "stream source mutated: {response}");
            assert!(
                response.contains("read-only"),
                "stream authority: {response}"
            );
            assert_eq!(
                fs::read(store.pending_path()).expect("read pending after stream"),
                pending_before
            );
            shutdown_worker(url, query);
        }
    };
    fs::remove_dir_all(root).expect("remove stream source fixture");
}

#[test]
fn source_selector_dpk_is_offline_and_read_only() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-dpk-{}", Uuid::new_v4()));
    {
        fs::create_dir_all(&root).expect("create DPK fixture");
        let archive = DpkManifest::new(
            "soda",
            "review",
            "client",
            1_757_000_000,
            vec!["offline review".to_owned()],
            vec![DpkRecord::new(
                1,
                DpkAction::Edit,
                DpkFileType::Text,
                "//depot/tracked.txt",
                1,
                "tracked.txt",
                Some(b"before\n".to_vec()),
                Some(b"after\n".to_vec()),
                None,
            )],
        );
        dpk::write_archive(&root.join("review.dpk"), &archive).expect("write DPK fixture");

        if cfg!(windows) {
            // Captured DPK is the native read-only viewer, not a viewerless
            // browser worker. Its source and immutable archive remain covered.
            let before = fs::read(root.join("review.dpk")).expect("original archive");
            let output = Command::new(env!("CARGO_BIN_EXE_sd"))
                .args(["vdiff", "review.dpk", "-w"])
                .current_dir(&root)
                .output()
                .expect("native viewerless DPK refusal");
            assert_eq!(output.status.code(), Some(1));
            let rejected: Value =
                serde_json::from_slice(&output.stdout).expect("structured refusal");
            assert_eq!(rejected["ok"], false);
            assert_eq!(
                rejected["error"],
                "soda: captured native vdiff does not support viewerless -w."
            );
            let source = soda_rs::review_captured::resolve_offline_review_source(
                "vdiff",
                Some("review.dpk"),
                &soda_rs::review_source::ReviewSourceOptions::default(),
                None,
                &root,
            )
            .expect("native offline DPK source")
            .expect("resolved source");
            assert!(source.records.iter().any(|record| record["kind"] == "meta"
                && record["sourceKind"] == "dpk"
                && record["sourceId"] == "review.dpk"
                && record["readOnly"] == true));
            let file = source
                .records
                .iter()
                .find(|record| record["kind"] == "file")
                .expect("captured file");
            assert_eq!(file["oldContent"], "before\n");
            assert_eq!(file["newContent"], "after\n");
            assert_eq!(
                fs::read(root.join("review.dpk")).expect("unchanged archive"),
                before
            );
            assert!(
                !root.join(".sd").exists(),
                "offline source must not invent a workspace/session"
            );
            fs::remove_dir_all(&root).expect("remove native offline DPK fixture");
            return;
        }
        let before = fs::read(root.join("review.dpk")).expect("original archive");
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "review.dpk", "-w"])
            .current_dir(&root)
            .output()
            .expect("unsupported native DPK refusal");
        assert_eq!(output.status.code(), Some(1));
        let rejected: Value = serde_json::from_slice(&output.stdout).expect("structured refusal");
        assert_eq!(rejected["ok"], false);
        assert_eq!(rejected["error"], "soda: captured native vdiff is unsupported on this platform until a native port is available. Windows is required.");
        assert_eq!(
            fs::read(root.join("review.dpk")).expect("retained archive"),
            before
        );
        assert!(
            !root.join(".sd").exists(),
            "unsupported viewer cannot invent a workspace/session"
        );
    };
    remove_dir_after_worker_shutdown(&root);
}

#[test]
fn native_vdiff_worker_serves_authorized_data_and_cleans_up_its_session() {
    let root = fixture();
    {
        let mut worker = Worker(
            Command::new(env!("CARGO_BIN_EXE_sd"))
                .args(["vdiff", "--__vdiff-worker"])
                .current_dir(&root)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start native VDiff worker"),
        );
        let mut ready = String::new();
        BufReader::new(worker.0.stdout.take().expect("worker readiness pipe"))
            .read_line(&mut ready)
            .expect("read worker readiness");
        let ready: Value = serde_json::from_str(&ready).expect("JSON worker readiness");
        assert_eq!(ready["ok"], true, "worker did not become ready: {ready}");
        let url = ready["url"].as_str().expect("worker URL");
        let session_id = ready["sessionId"].as_str().expect("review session ID");
        let (origin, query) = url.split_once("/?").expect("token URL");
        assert!(
            origin.starts_with("http://127.0.0.1:"),
            "loopback only: {url}"
        );

        let (status, _, health) = request(url, "GET", "/healthz");
        assert_eq!(status, 200);
        assert_eq!(
            serde_json::from_str::<Value>(&health).expect("health JSON")["ok"],
            true
        );
        assert_eq!(request(url, "GET", "/").0, 403);
        let (status, headers, page) = request(url, "GET", &format!("/?{query}"));
        assert_eq!(status, 200);
        assert!(headers
            .to_ascii_lowercase()
            .contains("content-type: text/html; charset=utf-8"));
        assert!(page.contains("connect-src 'self'"));
        assert!(page.contains("id=\"review-stream\""));
        assert!(page.contains("tracked.txt"));
        fs::write(root.join("tracked.txt"), "refreshed\n").expect("change file during review");
        let (status, _, refreshed) = request(url, "GET", &format!("/?{query}"));
        assert_eq!(status, 200);
        assert!(refreshed.contains("+refreshed"));
        assert_eq!(request(url, "GET", "/data").0, 403);
        let (status, headers, body) = request(url, "GET", &format!("/data?{query}"));
        assert_eq!(status, 200);
        assert!(headers
            .to_ascii_lowercase()
            .contains("referrer-policy: no-referrer"));
        let data: Value = serde_json::from_str(&body).expect("data JSON");
        assert_eq!(data["ok"], true);
        assert!(data["data"]
            .as_array()
            .expect("review records")
            .iter()
            .any(|record| { record["kind"] == "file" && record["path"] == "tracked.txt" }));
        assert_eq!(request(url, "GET", &format!("/sources?{query}")).0, 404);
        assert_eq!(
            request(url, "GET", &format!("/source?{query}&id=HEAD")).0,
            404
        );

        let sessions = soda_rs::review_sessions::list_review_sessions(root.join(".sd"))
            .expect("list active sessions");
        assert!(sessions
            .iter()
            .any(|session| session.session_id == session_id));
        assert_eq!(request(url, "POST", "/shutdown").0, 403);
        assert_eq!(request(url, "POST", &format!("/shutdown?{query}")).0, 200);
        assert!(worker
            .0
            .wait()
            .expect("wait for clean worker exit")
            .success());
        assert!(
            soda_rs::review_sessions::list_review_sessions(root.join(".sd"))
                .expect("list sessions after shutdown")
                .iter()
                .all(|session| session.session_id != session_id),
            "the worker must dispose its session after shutdown"
        );
    };
    fs::remove_dir_all(&root).expect("remove fixture directory");
}

#[test]
fn no_window_vdiff_launches_one_detached_native_worker() {
    let root = fixture();
    {
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-w"])
            .current_dir(&root)
            .output()
            .expect("launch no-window VDiff");
        let launch: Value = serde_json::from_slice(&output.stdout).expect("JSON launch result");
        assert!(
            output.status.success(),
            "no-window launcher failed: {launch}"
        );
        let details = &launch["data"][0];
        let url = details["url"].as_str().expect("worker URL");
        let session_id = details["sessionId"].as_str().expect("review session");
        let (_, query) = url.split_once("/?").expect("token URL");
        assert_eq!(request(url, "GET", "/healthz").0, 200);
        let (status, _, page) = request(url, "GET", &format!("/?{query}"));
        assert_eq!(status, 200);
        assert!(page.contains("id=\"review-stream\""));
        assert_eq!(request(url, "GET", "/data").0, 403);
        assert_eq!(request(url, "GET", &format!("/data?{query}")).0, 200);
        assert_eq!(request(url, "POST", &format!("/shutdown?{query}")).0, 200);

        // The worker test's observed startup and shutdown took under 0.5 s locally.
        let deadline = Instant::now() + Duration::from_secs(5);
        while soda_rs::review_sessions::list_review_sessions(root.join(".sd"))
            .expect("read session cleanup")
            .iter()
            .any(|session| session.session_id == session_id)
        {
            assert!(
                Instant::now() < deadline,
                "worker did not dispose its session"
            );
            std::thread::yield_now();
        }
        assert_eq!(details["window"], "skipped");
    };
    fs::remove_dir_all(&root).expect("remove fixture directory");
}

#[test]
fn history_vdiff_keeps_tabs_independent_and_advertises_new_commits() {
    let root = fixture();
    {
        let selected_commit = commit_worktree(&root, "after");
        fs::write(root.join("tracked.txt"), "working tree\n").expect("write live worktree");
        fs::write(root.join("working-only.txt"), "tab working set\n")
            .expect("write working-only file");
        let status = soda_rs::render_at(&root, ["status"]);
        assert_eq!(status.exit_code, 0, "prepare history fixture status");
        let worktree = soda_rs::status::run(&["--summary".to_owned()], &root)
            .expect("read history fixture worktree")["summary"]["worktree"]
            .as_str()
            .expect("history fixture worktree")
            .to_owned();
        let repository = Repository::open(&root).expect("read history fixture repository");
        let have_rev = repository
            .head()
            .expect("read history fixture HEAD")
            .peel_to_commit()
            .expect("read history fixture commit")
            .tree()
            .expect("read history fixture tree")
            .get_path(Path::new("tracked.txt"))
            .expect("read history fixture blob")
            .id()
            .to_string();
        let store = soda_rs::workspace_store::WorkspaceStore::new(
            soda_rs::workspace_paths::WorkspacePaths::new(root.join(".sd")),
            worktree,
        );
        for opened in [
            soda_rs::sidecar::OpenedFile {
                workspace_path: "tracked.txt".to_owned(),
                depot_path: "//depot/tracked.txt".to_owned(),
                action: "edit".to_owned(),
                file_type: "text".to_owned(),
                have_rev,
                opened_at: "2026-09-30T00:00:00.000Z".to_owned(),
                auto: None,
            },
            soda_rs::sidecar::OpenedFile {
                workspace_path: "working-only.txt".to_owned(),
                depot_path: "//depot/working-only.txt".to_owned(),
                action: "add".to_owned(),
                file_type: "text".to_owned(),
                have_rev: String::new(),
                opened_at: "2026-09-30T00:00:00.000Z".to_owned(),
                auto: None,
            },
        ] {
            store
                .open_file("default", opened, "2026-09-30T00:00:00.000Z")
                .expect("open history fixture file");
        }
        let output = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "...", "-m", "3trailing", "-w"])
            .current_dir(&root)
            .output()
            .expect("launch history VDiff");
        let launch: Value = serde_json::from_slice(&output.stdout).expect("JSON launch result");
        assert!(
            output.status.success(),
            "history no-window launcher failed: {launch}"
        );
        let details = &launch["data"][0];
        let url = details["url"].as_str().expect("worker URL");
        let session_id = details["sessionId"].as_str().expect("review session");
        let (_, query) = url.split_once("/?").expect("token URL");
        let initial_structure =
            soda_rs::review_sessions::read_review_session_structure(root.join(".sd"), session_id)
                .expect("read initial review structure")
                .expect("initial review structure");
        assert_eq!(initial_structure.files.len(), 2);

        assert_eq!(request(url, "GET", "/sources").0, 403);
        assert_eq!(
            request(url, "GET", &format!("/source?id={selected_commit}")).0,
            403
        );
        let (status, _, body) = request(url, "GET", &format!("/sources?{query}"));
        assert_eq!(status, 200, "history sources: {body}");
        let sources: Value = serde_json::from_str(&body).expect("history sources JSON");
        let advertised = sources["data"].as_array().expect("advertised sources");
        assert_eq!(advertised.len(), 2, "bounded history depth: {sources}");
        assert!(advertised
            .iter()
            .any(|source| source["id"] == selected_commit));

        let (status, _, body) = request(url, "GET", &format!("/source?{query}&id=not-advertised"));
        assert_eq!(status, 200, "unknown history source response: {body}");
        let unknown: Value = serde_json::from_str(&body).expect("unknown source JSON");
        assert_eq!(unknown["ok"], false);
        assert!(unknown["error"]
            .as_str()
            .expect("unknown source error")
            .contains("unknown source id"));

        let (status, _, body) =
            request(url, "GET", &format!("/source?{query}&id={selected_commit}"));
        assert_eq!(status, 200, "select advertised source: {body}");
        let selected: Value = serde_json::from_str(&body).expect("selected source JSON");
        assert!(selected["data"]
            .as_array()
            .expect("selected source records")
            .iter()
            .any(|record| {
                record["kind"] == "meta"
                    && record["sourceKind"] == "commit"
                    && record["sourceId"] == selected_commit
            }));
        assert_eq!(
            soda_rs::review_sessions::read_review_session_structure(root.join(".sd"), session_id)
                .expect("read structure after commit selection")
                .expect("structure after commit selection"),
            initial_structure
        );

        let working_action = serde_json::json!({
            "action": "assign",
            "cl": "working-tab",
            "files": ["tracked.txt"]
        });
        let (status, response) = post_action(url, &format!("/action?{query}"), &working_action);
        assert_eq!(
            status, 200,
            "working-set tab lost mutation authority: {response}"
        );
        let pending_after_working =
            fs::read(store.pending_path()).expect("read pending after working tab action");

        let commit_action = serde_json::json!({
            "action": "assign",
            "cl": "must-not-apply",
            "files": ["tracked.txt"]
        });
        let (status, response) = post_action(
            url,
            &format!("/action?{query}&source={selected_commit}"),
            &commit_action,
        );
        assert_ne!(
            status, 200,
            "commit tab used working-set authority: {response}"
        );
        assert!(
            response.contains("read-only"),
            "commit tab authority guard: {response}"
        );
        assert_eq!(
            fs::read(store.pending_path()).expect("read pending after commit tab action"),
            pending_after_working
        );
        let structure_after_working =
            soda_rs::review_sessions::read_review_session_structure(root.join(".sd"), session_id)
                .expect("read structure after working action")
                .expect("structure after working action");

        fs::write(root.join("tracked.txt"), "fresh commit\n").expect("write fresh commit");
        let fresh_commit = commit_worktree(&root, "fresh after worker start");
        let (status, _, body) = request(url, "GET", &format!("/sources?{query}"));
        assert_eq!(status, 200, "refresh history sources: {body}");
        let refreshed: Value = serde_json::from_str(&body).expect("refreshed sources JSON");
        assert!(refreshed["data"]
            .as_array()
            .expect("refreshed advertised sources")
            .iter()
            .any(|source| source["id"] == fresh_commit));
        let (status, _, body) = request(url, "GET", &format!("/source?{query}&id={fresh_commit}"));
        assert_eq!(status, 200, "select newly advertised source: {body}");
        assert_eq!(
            soda_rs::review_sessions::read_review_session_structure(root.join(".sd"), session_id)
                .expect("read structure after fresh source")
                .expect("structure after fresh source"),
            structure_after_working
        );

        assert_eq!(request(url, "POST", &format!("/shutdown?{query}")).0, 200);
    };
    fs::remove_dir_all(root).expect("remove history fixture");
}

#[test]
fn browser_action_uses_the_same_bound_review_app_and_requires_the_token() {
    let root = fixture();
    {
        let status = soda_rs::render_at(&root, ["status"]);
        assert_eq!(
            status.exit_code, 0,
            "prepare opened worktree: {}",
            status.stdout
        );
        let worktree = soda_rs::status::run(&["--summary".to_owned()], &root)
            .expect("read fixture worktree")["summary"]["worktree"]
            .as_str()
            .expect("fixture worktree name")
            .to_owned();
        let repository = Repository::open(&root).expect("read fixture Git repository");
        let have_rev = repository
            .head()
            .expect("read fixture HEAD")
            .peel_to_commit()
            .expect("read fixture commit")
            .tree()
            .expect("read fixture tree")
            .get_path(Path::new("tracked.txt"))
            .expect("read fixture blob")
            .id()
            .to_string();
        let store = soda_rs::workspace_store::WorkspaceStore::new(
            soda_rs::workspace_paths::WorkspacePaths::new(root.join(".sd")),
            worktree,
        );
        store
            .open_file(
                "default",
                soda_rs::sidecar::OpenedFile {
                    workspace_path: "tracked.txt".to_owned(),
                    depot_path: "//depot/tracked.txt".to_owned(),
                    action: "edit".to_owned(),
                    file_type: "text".to_owned(),
                    have_rev,
                    opened_at: "2026-09-30T00:00:00.000Z".to_owned(),
                    auto: None,
                },
                "2026-09-30T00:00:00.000Z",
            )
            .expect("open reviewed fixture file");
        let mut worker = Worker(
            Command::new(env!("CARGO_BIN_EXE_sd"))
                .args(["vdiff", "--__vdiff-worker"])
                .current_dir(&root)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("start native review worker"),
        );
        let mut ready = String::new();
        BufReader::new(worker.0.stdout.take().expect("worker readiness"))
            .read_line(&mut ready)
            .expect("read worker URL");
        let ready: Value = serde_json::from_str(&ready).expect("parse readiness");
        let url = ready["url"].as_str().expect("worker URL");
        let (_, query) = url.split_once("/?").expect("token query");
        let session = ready["sessionId"].as_str().expect("worker review session");
        assert_eq!(request(url, "GET", "/live").0, 403);
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200, "live polling: {body}");
        assert!(serde_json::from_str::<Value>(&body).unwrap()["liveRevision"].is_u64());
        let navigation = soda_rs::review_command::run(
            &[
                "navigate".to_owned(),
                session.to_owned(),
                "-f".to_owned(),
                "tracked.txt".to_owned(),
            ],
            &root,
        )
        .expect("request browser navigation");
        assert_eq!(navigation["status"], "accepted");
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200, "pending navigation: {body}");
        let pending: Value = serde_json::from_str(&body).expect("navigation JSON");
        assert_eq!(pending["pendingNavigate"]["target"]["file"], "tracked.txt");
        let (status, body) = post_action(
            url,
            &format!("/navigate?{query}"),
            &serde_json::json!({"ack": true, "id": navigation["commandId"], "status": "applied"}),
        );
        assert_eq!(status, 200, "acknowledge browser navigation: {body}");
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200, "after navigation ack: {body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["pendingNavigate"],
            Value::Null
        );
        assert_eq!(request(url, "GET", "/threads").0, 403);
        let journal = root
            .join(".sd")
            .join("review")
            .join("sessions")
            .join(session)
            .join("journal.ndjson");
        let before_invalid_note = fs::read(&journal).expect("read review journal");
        let (status, response) = post_action(
            url,
            &format!("/note?{query}"),
            &serde_json::json!({"action": "note", "body": ""}),
        );
        assert_eq!(status, 400, "reject blank browser note: {response}");
        assert_eq!(
            fs::read(&journal).expect("read journal after blank note"),
            before_invalid_note
        );
        let (status, body) = post_action(
            url,
            &format!("/note?{query}"),
            &serde_json::json!({"action": "note", "body": "Review this line", "file": "tracked.txt", "line": 1}),
        );
        assert_eq!(status, 200, "post browser review note: {body}");
        let posted: Value = serde_json::from_str(&body).expect("posted note");
        let task_id = posted["data"]["taskId"].as_str().expect("note task ID");
        let (status, _, body) = request(url, "GET", &format!("/threads?{query}"));
        assert_eq!(status, 200, "list browser review threads: {body}");
        let threads: Value = serde_json::from_str(&body).expect("thread list");
        assert_eq!(threads["data"]["threads"][0]["taskId"], task_id);
        let (status, body) = post_action(
            url,
            &format!("/note?{query}"),
            &serde_json::json!({"action": "resolve", "taskId": task_id}),
        );
        assert_eq!(status, 200, "resolve browser review note: {body}");
        let (status, body) = post_action(
            url,
            &format!("/note?{query}"),
            &serde_json::json!({"action": "note", "taskId": task_id, "body": "Follow-up"}),
        );
        assert_eq!(status, 200, "reopen browser review thread: {body}");
        let reopened: Value = serde_json::from_str(&body).expect("reopened thread");
        assert_eq!(reopened["data"]["status"], "active");
        assert_eq!(reopened["data"]["messages"].as_array().unwrap().len(), 2);
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200);
        assert!(
            serde_json::from_str::<Value>(&body).unwrap()["threadRev"]
                .as_u64()
                .unwrap()
                > 0
        );
        let (status, _, page) = request(url, "GET", &format!("/?{query}"));
        assert_eq!(status, 200);
        assert!(page.contains("id=\"action-status\""));
        assert!(page.contains("action: \"assign\""));
        assert!(page.contains("action: \"chunk\""));
        assert_eq!(request(url, "GET", "/file?path=tracked.txt").0, 403);
        assert_eq!(request(url, "GET", "/blame?path=tracked.txt").0, 403);
        assert_eq!(
            request(
                url,
                "GET",
                &format!("/blame?{query}&path=tracked.txt&side=unknown")
            )
            .0,
            400
        );
        let (status, _, body) = request(
            url,
            "GET",
            &format!("/file?{query}&path=tracked.txt&cl=default"),
        );
        assert_eq!(status, 200, "review file detail: {body}");
        assert!(
            serde_json::from_str::<Value>(&body).unwrap()["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|record| record["kind"] == "file" && record["path"] == "tracked.txt"),
            "file detail response: {body}"
        );
        let (status, _, encoded) = request(
            url,
            "GET",
            &format!("/file?{query}&path=tracked%2Etxt&cl=default"),
        );
        assert_eq!(status, 200, "URL-decoded file detail: {encoded}");
        let (status, _, body) = request(
            url,
            "GET",
            &format!("/blame?{query}&path=tracked.txt&cl=default&side=target"),
        );
        assert_eq!(status, 200, "review blame: {body}");
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["data"][0]["line"],
            1
        );
        let (status, _, body) = request(
            url,
            "GET",
            &format!("/blame?{query}&path=tracked.txt&cl=default&side=TARGET"),
        );
        assert_eq!(status, 200, "case-insensitive blame side: {body}");
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200);
        let before_pending_change = serde_json::from_str::<Value>(&body).unwrap()["liveRevision"]
            .as_u64()
            .expect("revision before external changelist assignment");
        store
            .assign_files(&["tracked.txt".to_owned()], "elsewhere", "external")
            .expect("assign from another process");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
            assert_eq!(status, 200, "live pending-state watch: {body}");
            if serde_json::from_str::<Value>(&body).unwrap()["liveRevision"]
                .as_u64()
                .unwrap_or(0)
                > before_pending_change
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not observe an external changelist assignment"
            );
            std::thread::yield_now();
        }
        let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
        assert_eq!(status, 200);
        let before_worktree_change = serde_json::from_str::<Value>(&body).unwrap()["liveRevision"]
            .as_u64()
            .expect("revision before worktree change");
        fs::write(root.join("tracked.txt"), "live changed\n").expect("change watched file");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (status, _, body) = request(url, "GET", &format!("/live?{query}"));
            assert_eq!(status, 200, "live watch response: {body}");
            let update: Value = serde_json::from_str(&body).expect("live watch JSON");
            if update["liveRevision"].as_u64().unwrap_or(0) > before_worktree_change {
                assert_eq!(update["watching"], true);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not observe worktree change"
            );
            std::thread::yield_now();
        }
        let action = serde_json::json!({
            "action": "assign",
            "cl": "reviewed",
            "files": ["tracked.txt"]
        });
        assert_eq!(post_action(url, "/action", &action).0, 403);
        let (status, response) = post_action(url, &format!("/action?{query}"), &action);
        assert_eq!(status, 200, "review action: {response}");
        let body: Value = serde_json::from_str(&response).expect("JSON action response");
        assert_eq!(body["ok"], true);
        assert!(
            body["data"]
                .as_array()
                .expect("review records")
                .iter()
                .any(|record| record["kind"] == "file"
                    && record["path"] == "tracked.txt"
                    && record["cl"] == "reviewed"),
            "updated records: {body}"
        );
        let invalid = serde_json::json!({
            "action": "chunk", "cl": "chunked", "file": "tracked.txt", "line": "bad"
        });
        let pending_before =
            fs::read(store.pending_path()).expect("read pending before invalid action");
        let (status, response) = post_action(url, &format!("/action?{query}"), &invalid);
        assert_eq!(status, 500);
        assert!(response.contains("line"));
        assert_eq!(
            fs::read(store.pending_path()).expect("read pending after invalid action"),
            pending_before
        );
        let chunk = serde_json::json!({
            "action": "chunk", "cl": "chunked", "file": "tracked.txt", "line": 1
        });
        let (status, response) = post_action(url, &format!("/action?{query}"), &chunk);
        assert_eq!(status, 200, "assign chunk: {response}");
        assert_eq!(
            store
                .read("now")
                .expect("read assigned chunk")
                .chunk_ownership
                .as_ref()
                .unwrap()["//depot/tracked.txt"][0]
                .cl,
            "chunked"
        );
        assert_eq!(request(url, "POST", &format!("/shutdown?{query}")).0, 200);
        assert!(worker.0.wait().expect("reap review worker").success());
    };
    fs::remove_dir_all(root).expect("remove review fixture");
}

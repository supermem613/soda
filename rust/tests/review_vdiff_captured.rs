use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use uuid::Uuid;

const RETIREMENT_ERROR: &str = "soda: vdiff -o static HTML export has been removed. Remove -o <file> to open the viewer; captured JSON (-p/-i) and DPK inputs remain supported. Use sd diff for JSON capture.";
const OUTPUT_SENTINEL: &[u8] = b"existing static output sentinel";

fn captured_diff() -> Value {
    // Windows process arguments are limited to 32,767 UTF-16 code units. This
    // record proves the capture body is not transported on the command line.
    let command_line_oversized_content = "x".repeat(40_000);
    json!({
        "ok": true,
        "command": "diff",
        "data": [
            {"kind": "meta", "head": "abc123"},
            {
                "kind": "file",
                "path": "tracked.txt",
                "cl": "default",
                "action": "edit",
                "diff": "@@ -1,1 +1,1 @@\n-before\n+after\n"
            },
            {
                "kind": "file",
                "path": "large.txt",
                "cl": "default",
                "action": "add",
                "newContent": command_line_oversized_content
            }
        ]
    })
}

fn request(url: &str, method: &str, path: &str, body: Option<&Value>) -> (u16, String, String) {
    let authority = url
        .strip_prefix("http://")
        .expect("loopback URL")
        .split('/')
        .next()
        .expect("URL authority");
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut socket = TcpStream::connect(authority).expect("connect to captured VDiff worker");
    write!(
        socket,
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .expect("send captured VDiff request");
    let mut text = String::new();
    socket
        .read_to_string(&mut text)
        .expect("read captured VDiff response");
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
    let body = if headers
        .lines()
        .any(|line| line.eq_ignore_ascii_case("Transfer-Encoding: chunked"))
    {
        decode_chunked_body(body)
    } else {
        body.to_owned()
    };
    (status, headers.to_owned(), body)
}

fn decode_chunked_body(body: &str) -> String {
    let mut remaining = body.as_bytes();
    let mut decoded = Vec::new();
    loop {
        let line_end = remaining
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .expect("chunk size terminator");
        let size = std::str::from_utf8(&remaining[..line_end])
            .expect("UTF-8 chunk size")
            .split(';')
            .next()
            .and_then(|value| usize::from_str_radix(value, 16).ok())
            .expect("hex chunk size");
        remaining = &remaining[line_end + 2..];
        if size == 0 {
            break;
        }
        decoded.extend_from_slice(&remaining[..size]);
        remaining = &remaining[size + 2..];
    }
    String::from_utf8(decoded).expect("UTF-8 captured VDiff response")
}

fn launch_details(launch: &Value) -> (&str, &str, PathBuf) {
    let details = &launch["data"][0];
    let url = details["url"].as_str().expect("captured worker URL");
    let (_, query) = url.split_once("/?").expect("captured worker token");
    let log_path = PathBuf::from(details["logPath"].as_str().expect("captured worker log"));
    (url, query, log_path)
}

fn capture_directory_for_log(log_path: &Path) -> PathBuf {
    let launch_id = log_path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("worker-"))
        .and_then(|name| name.strip_suffix(".log"))
        .expect("worker launch id");
    log_path
        .parent()
        .expect("worker diagnostics directory")
        .join(format!("capture-{launch_id}"))
}

fn assert_worker_stops(url: &str, root: &Path) {
    let authority = url
        .strip_prefix("http://")
        .expect("loopback URL")
        .split('/')
        .next()
        .expect("URL authority");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if TcpStream::connect(authority).is_err() {
            match fs::remove_dir_all(root) {
                Ok(()) => return,
                Err(_) if Instant::now() < deadline => {}
                Err(error) => panic!("captured VDiff worker retained its directory: {error}"),
            }
        } else if Instant::now() >= deadline {
            panic!("captured VDiff worker did not stop");
        }
        std::thread::yield_now();
    }
}

fn assert_captured_worker_contract(launch: &Value, root: &Path) {
    let details = &launch["data"][0];
    assert_eq!(details["window"], "skipped");
    assert!(details["sessionId"].is_null());
    assert!(
        !root.join(".sd").exists(),
        "captured review must not initialize a Soda workspace"
    );
    let (url, query, log_path) = launch_details(launch);
    assert!(
        !capture_directory_for_log(&log_path).exists(),
        "worker must remove the capture artifact before readiness"
    );

    let (status, _, body) = request(url, "GET", &format!("/?{query}"), None);
    assert_eq!(status, 200, "captured review page: {body}");
    assert!(body.contains("Content-Security-Policy"));
    assert!(body.contains("tracked.txt"));

    let (status, _, body) = request(url, "GET", &format!("/data?{query}"), None);
    assert_eq!(status, 200, "captured review data: {body}");
    let data: Value = serde_json::from_str(&body).expect("captured review data JSON");
    assert_eq!(data["watching"], false);
    assert!(data["data"]
        .as_array()
        .expect("captured records")
        .iter()
        .any(|record| record["path"] == "tracked.txt"));

    for (method, route, expected) in [
        ("GET", format!("/file?{query}&path=tracked.txt"), 400),
        (
            "GET",
            format!("/blame?{query}&path=tracked.txt&side=target"),
            400,
        ),
        ("GET", format!("/source?{query}&id=abc123"), 404),
        ("GET", format!("/threads?{query}"), 409),
        ("POST", format!("/note?{query}"), 409),
        ("POST", format!("/navigate?{query}"), 409),
    ] {
        let (status, _, body) = request(url, method, &route, None);
        assert_eq!(status, expected, "{method} {route}: {body}");
        assert!(
            body.contains("unavailable")
                || body.contains("initialized Soda workspace")
                || body.contains("not found"),
            "{method} {route} must explain the read-only offline boundary: {body}"
        );
    }

    let action = json!({
        "action": "assign",
        "cl": "must-not-apply",
        "files": ["tracked.txt"]
    });
    let (status, _, body) = request(url, "POST", &format!("/action?{query}"), Some(&action));
    assert_eq!(status, 409, "captured action: {body}");
    assert!(
        body.contains("read-only"),
        "captured action boundary: {body}"
    );

    let (status, _, body) = request(url, "POST", &format!("/shutdown?{query}"), None);
    assert_eq!(status, 200, "captured shutdown: {body}");
    assert_worker_stops(url, root);
}

#[test]
fn default_vdiff_requires_a_workspace_before_opening_a_browser() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-default-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create default review fixture");
    git2::Repository::init(&root).expect("initialize Git fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .arg("vdiff")
        .current_dir(&root)
        .output()
        .expect("run default VDiff");
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("initialized Soda workspace"),
        "default route must require an initialized workspace: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    fs::remove_dir_all(&root).expect("remove default review fixture");
}

#[test]
fn vdiff_static_export_dpk_is_retired() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-dpk-retired-{}", Uuid::new_v4()));
    let output = root.join("review.html");
    fs::create_dir_all(&root).expect("create offline DPK fixture");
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
    fs::write(&output, OUTPUT_SENTINEL).expect("prewrite static output sentinel");

    let run = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["vdiff", "review.dpk", "-o", "review.html"])
        .current_dir(&root)
        .output()
        .expect("run DPK static-export refusal");
    let preserved_output = fs::read(&output).ok();
    fs::remove_dir_all(&root).expect("remove offline DPK fixture");

    assert_eq!(preserved_output.as_deref(), Some(OUTPUT_SENTINEL));
    assert_eq!(run.status.code(), Some(1));
    let envelope: Value = serde_json::from_slice(&run.stdout).expect("parse refusal envelope");
    assert_eq!(envelope["command"], "vdiff");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"], RETIREMENT_ERROR);
}

#[test]
fn vdiff_static_export_captured_file_is_retired() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-captured-retired-{}", Uuid::new_v4()));
    let input = root.join("diff.json");
    let output = root.join("review.html");
    fs::create_dir_all(&root).expect("create captured file fixture");
    {
        fs::write(
            &input,
            json!({
                "ok": true,
                "command": "diff",
                "data": [
                    {"kind": "meta", "head": "abc123"},
                    {
                        "kind": "file",
                        "path": "first.txt",
                        "cl": "default",
                        "action": "edit",
                        "diff": "@@ -1,1 +1,1 @@\n-old\n+new\n"
                    },
                    {
                        "kind": "file",
                        "path": "second.txt",
                        "cl": "feature",
                        "action": "add",
                        "newContent": "second\n"
                    },
                    {
                        "kind": "merge",
                        "path": "conflict.txt",
                        "currentRef": "main",
                        "otherRef": "feature",
                        "result": "resolved\n"
                    },
                    {
                        "kind": "mergeChunk",
                        "path": "conflict.txt",
                        "chunk": "0",
                        "ordinal": 0,
                        "status": "unresolved",
                        "base": "base\n",
                        "current": "ours\n",
                        "other": "theirs\n"
                    }
                ]
            })
            .to_string(),
        )
        .expect("write captured diff");
        fs::write(&output, OUTPUT_SENTINEL).expect("prewrite static output sentinel");
        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-p", "diff.json", "-o", "review.html"])
            .current_dir(&root)
            .output()
            .expect("run captured-file static-export refusal");
        let preserved_output = fs::read(&output).ok();
        fs::remove_dir_all(&root).expect("remove captured file fixture");

        assert_eq!(preserved_output.as_deref(), Some(OUTPUT_SENTINEL));
        assert_eq!(run.status.code(), Some(1));
        let envelope: Value = serde_json::from_slice(&run.stdout).expect("parse refusal envelope");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["error"], RETIREMENT_ERROR);
    }
}

#[test]
fn vdiff_static_export_captured_stdin_is_retired() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-stdin-retired-{}", Uuid::new_v4()));
    let output = root.join("review.html");
    fs::create_dir_all(&root).expect("create captured stdin fixture");
    fs::write(&output, OUTPUT_SENTINEL).expect("prewrite static output sentinel");
    {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-i", "-o", "review.html"])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start captured-stdin static-export refusal");
        child
            .stdin
            .take()
            .expect("stdin should be available")
            .write_all(
                json!({"ok":true,"command":"diff","data":[{"kind":"meta","head":"abc123"}]})
                    .to_string()
                    .as_bytes(),
            )
            .expect("write captured diff");
        let run = child
            .wait_with_output()
            .expect("finish captured-stdin static-export refusal");
        let preserved_output = fs::read(&output).ok();
        fs::remove_dir_all(&root).expect("remove captured stdin fixture");

        assert_eq!(preserved_output.as_deref(), Some(OUTPUT_SENTINEL));
        assert_eq!(run.status.code(), Some(1));
        let envelope: Value = serde_json::from_slice(&run.stdout).expect("parse refusal envelope");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["error"], RETIREMENT_ERROR);
    };
}

#[test]
fn vdiff_static_export_refusal_precedes_stdin() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-refusal-stdin-{}", Uuid::new_v4()));
    let output = root.join("review.html");
    fs::create_dir_all(&root).expect("create early-refusal fixture");
    fs::write(&output, OUTPUT_SENTINEL).expect("prewrite static output sentinel");

    let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["vdiff", "-i", "-o", "review.html"])
        .current_dir(&root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start early-refusal probe");
    let child_stdin = child.stdin.take();

    // Public CLI startup probe on this checkout: 46 ms; allow a five-second watchdog.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut status_while_stdin_open = None;
    let mut poll_error = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => {
                status_while_stdin_open = Some(status);
                break;
            }
            Ok(None) => std::thread::yield_now(),
            Err(error) => {
                poll_error = Some(error.to_string());
                break;
            }
        }
    }
    let timed_out = status_while_stdin_open.is_none() && poll_error.is_none();
    let stdin_was_open_at_completion = status_while_stdin_open.is_some() && child_stdin.is_some();

    let teardown = if timed_out || poll_error.is_some() {
        let kill = child.kill();
        let wait = child.wait();
        drop(child_stdin);
        Some((kill, wait))
    } else {
        drop(child_stdin);
        None
    };
    let run_result = child.wait_with_output();
    let preserved_output = fs::read(&output).ok();
    let cleanup_result = fs::remove_dir_all(&root);

    assert!(
        cleanup_result.is_ok(),
        "remove early-refusal fixture: {cleanup_result:?}"
    );
    if let Some((kill, wait)) = teardown {
        assert!(kill.is_ok(), "kill early-refusal child: {kill:?}");
        assert!(wait.is_ok(), "wait for early-refusal child: {wait:?}");
    }
    assert!(
        poll_error.is_none(),
        "poll early-refusal child: {}",
        poll_error.unwrap_or_default()
    );
    assert!(
        !timed_out,
        "G11_RETIREMENT_EARLY_REFUSAL: child did not refuse static export while stdin remained open"
    );

    assert!(
        stdin_was_open_at_completion,
        "stdin must remain open when refusal completes"
    );
    assert_eq!(preserved_output.as_deref(), Some(OUTPUT_SENTINEL));
    let run = run_result.expect("collect early-refusal output");
    assert_eq!(run.status.code(), Some(1));
    let envelope: Value = serde_json::from_slice(&run.stdout).expect("parse refusal envelope");
    assert_eq!(envelope["command"], "vdiff");
    assert_eq!(envelope["ok"], false);
    assert_eq!(envelope["error"], RETIREMENT_ERROR);
}

#[test]
fn vdiff_captured_file_serves_read_only_live_review_without_a_repository() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-live-file-{}", Uuid::new_v4()));
    {
        fs::create_dir_all(&root).expect("create captured file fixture");
        fs::write(root.join("diff.json"), captured_diff().to_string())
            .expect("write captured file fixture");
        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-p", "diff.json", "-w"])
            .current_dir(&root)
            .output()
            .expect("launch captured file VDiff");
        assert!(
            run.status.success(),
            "captured file VDiff failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let launch: Value = serde_json::from_slice(&run.stdout).expect("captured file launch JSON");
        assert_captured_worker_contract(&launch, &root);
    };
    if root.exists() {
        fs::remove_dir_all(root).expect("remove captured file fixture");
    }
}

#[test]
fn vdiff_captured_stdin_serves_read_only_live_review_without_a_repository() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-live-stdin-{}", Uuid::new_v4()));
    {
        fs::create_dir_all(&root).expect("create captured stdin fixture");
        let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-i", "-w"])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("launch captured stdin VDiff");
        child
            .stdin
            .take()
            .expect("captured stdin pipe")
            .write_all(captured_diff().to_string().as_bytes())
            .expect("write captured stdin");
        let run = child
            .wait_with_output()
            .expect("finish captured stdin launch");
        assert!(
            run.status.success(),
            "captured stdin VDiff failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let launch: Value =
            serde_json::from_slice(&run.stdout).expect("captured stdin launch JSON");
        assert_captured_worker_contract(&launch, &root);
    };
    if root.exists() {
        fs::remove_dir_all(root).expect("remove captured stdin fixture");
    }
}

#[test]
fn malformed_captured_file_fails_before_worker_handoff() {
    let root =
        std::env::temp_dir().join(format!("soda-vdiff-malformed-capture-{}", Uuid::new_v4()));
    {
        fs::create_dir_all(&root).expect("create malformed captured fixture");
        fs::write(root.join("diff.json"), "{not json").expect("write malformed captured fixture");
        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "-p", "diff.json", "-w"])
            .current_dir(&root)
            .output()
            .expect("run malformed captured VDiff");
        assert_eq!(run.status.code(), Some(1));
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(stdout.contains("cannot parse sd diff JSON"), "{stdout}");
        assert!(
            !stdout.contains("Worker log:"),
            "malformed capture reached the detached worker: {stdout}"
        );
    };
    fs::remove_dir_all(root).expect("remove malformed captured fixture");
}

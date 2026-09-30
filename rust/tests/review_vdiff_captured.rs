use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkRecord};
use uuid::Uuid;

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
fn vdiff_dpk_writes_static_html_without_a_repository() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-dpk-html-{}", Uuid::new_v4()));
    let output = root.join("review.html");
    let result = (|| {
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

        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "review.dpk", "-o", "review.html"])
            .current_dir(&root)
            .output()
            .expect("write offline DPK HTML");
        assert!(
            run.status.success(),
            "offline DPK HTML failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let html = fs::read_to_string(&output).expect("read offline DPK HTML");
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("tracked.txt"));
        assert!(html.contains("+after"));
    })();
    fs::remove_dir_all(root).expect("remove offline DPK fixture");
    result
}

#[test]
fn vdiff_captured_file_writes_self_contained_review_html() {
    let id = Uuid::new_v4();
    let input = std::env::temp_dir().join(format!("soda-vdiff-{id}.json"));
    let output = std::env::temp_dir().join(format!("soda-vdiff-{id}.html"));
    let result = (|| {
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
        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args([
                "vdiff",
                "-p",
                input.to_str().expect("UTF-8 input path"),
                "-o",
                output.to_str().expect("UTF-8 output path"),
            ])
            .output()
            .expect("run offline visual review");
        assert!(
            run.status.success(),
            "visual review failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let html = fs::read_to_string(&output).expect("read HTML artifact");
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("first.txt"));
        assert!(html.contains("second.txt"));
        assert!(html.contains(r#""diff":"@@ -1,0 +1,1 @@\n+second""#));
        assert!(html.contains("conflict.txt"));
        assert!(html.contains("\"currentName\":\"main\""));
        assert!(html.contains("\"other\":\"theirs\\n\""));
        assert!(html.contains("Content-Security-Policy"));
    })();
    fs::remove_file(&input).expect("remove captured fixture");
    if output.exists() {
        fs::remove_file(&output).expect("remove HTML artifact");
    }
    result
}

#[test]
fn vdiff_captured_stdin_writes_empty_review_html() {
    let output = std::env::temp_dir().join(format!("soda-vdiff-{}.html", Uuid::new_v4()));
    let result = (|| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args([
                "vdiff",
                "-i",
                "-o",
                output.to_str().expect("UTF-8 output path"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start stdin visual review");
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
            .expect("finish stdin visual review");
        assert!(
            run.status.success(),
            "stdin visual review failed: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: serde_json::Value =
            serde_json::from_slice(&run.stdout).expect("parse success envelope");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["data"][0]["recordCount"], 1);
        let html = fs::read_to_string(&output).expect("read empty HTML artifact");
        assert!(html.contains("No changed files"));
    })();
    if output.exists() {
        fs::remove_file(&output).expect("remove HTML artifact");
    }
    result
}

#[test]
fn vdiff_captured_file_serves_read_only_live_review_without_a_repository() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-live-file-{}", Uuid::new_v4()));
    let result = (|| {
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
    })();
    if root.exists() {
        fs::remove_dir_all(root).expect("remove captured file fixture");
    }
    result
}

#[test]
fn vdiff_captured_stdin_serves_read_only_live_review_without_a_repository() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-live-stdin-{}", Uuid::new_v4()));
    let result = (|| {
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
    })();
    if root.exists() {
        fs::remove_dir_all(root).expect("remove captured stdin fixture");
    }
    result
}

#[test]
fn malformed_captured_file_fails_before_worker_handoff() {
    let root =
        std::env::temp_dir().join(format!("soda-vdiff-malformed-capture-{}", Uuid::new_v4()));
    let result = (|| {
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
    })();
    fs::remove_dir_all(root).expect("remove malformed captured fixture");
    result
}

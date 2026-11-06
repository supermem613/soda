use std::fs;
#[cfg(windows)]
use std::io::Read;
use std::io::Write;
#[cfg(windows)]
use std::net::TcpStream;
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
fn launch_details(launch: &Value) -> (&str, &str, PathBuf) {
    let details = &launch["data"][0];
    let url = details["url"].as_str().expect("captured worker URL");
    let (_, query) = url.split_once("/?").expect("captured worker token");
    let log_path = PathBuf::from(details["logPath"].as_str().expect("captured worker log"));
    (url, query, log_path)
}

#[cfg(windows)]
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
#[cfg(windows)]
fn vdiff_dpk_uses_the_native_viewerless_contract() {
    let root = std::env::temp_dir().join(format!("soda-native-dpk-{}", Uuid::new_v4()));
    fs::create_dir(&root).expect("create offline DPK fixture");
    let archive = DpkManifest::new(
        "soda",
        "review",
        "client",
        1,
        vec!["offline review".to_owned()],
        vec![DpkRecord::new(
            1,
            DpkAction::Edit,
            DpkFileType::Text,
            "//depot/tracked.txt",
            1,
            "tracked.txt",
            Some(b"before\r\n".to_vec()),
            Some(b"after\r\n".to_vec()),
            None,
        )],
    );
    dpk::write_archive(&root.join("review.DPK"), &archive).expect("write native DPK fixture");
    let run = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["vdiff", "review.DPK", "-w"])
        .current_dir(&root)
        .output()
        .expect("run public DPK route");
    let receipt: Value = serde_json::from_slice(&run.stdout).expect("DPK route JSON");
    if !cfg!(windows) {
        assert_eq!(run.status.code(), Some(1));
        assert_eq!(receipt["ok"], false);
        assert_eq!(
            receipt["error"],
            soda_rs::review_vdiff::native_requires_windows("captured")
        );
        assert!(
            receipt["error"]
                .as_str()
                .is_some_and(|error| error.contains("Windows")),
            "public captured error must name Windows, got {}",
            receipt["error"]
        );
        assert!(
            !root.join(".sd").exists(),
            "unsupported viewer must not create a session"
        );
        fs::remove_dir_all(&root).expect("remove unsupported native DPK fixture");
        return;
    }
    if let Some(url) = receipt["data"][0]["url"].as_str() {
        let (_, query, _) = launch_details(&receipt);
        request(url, "POST", &format!("/shutdown?{query}"), None);
        assert_worker_stops(url, &root);
    } else {
        #[cfg(windows)]
        let _desktop = soda_native_test_support::ActiveDesktop::reserve()
            .expect("public DPK activation and owned termination reservation");
        let visible = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "review.DPK"])
            .current_dir(&root)
            .output()
            .expect("open public native DPK");
        let launched: Value =
            serde_json::from_slice(&visible.stdout).expect("native DPK launch JSON");
        let pid = sysinfo::Pid::from_u32(
            launched["data"][0]["viewerPid"]
                .as_u64()
                .expect("native DPK process receipt") as u32,
        );
        let mut processes = sysinfo::System::new();
        processes.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        let viewer = processes
            .process(pid)
            .expect("owned native DPK viewer is live");
        assert!(
            viewer.kill(),
            "stop only the receipt's owned native DPK viewer"
        );
        viewer
            .wait()
            .expect("owned native DPK viewer exits after termination");
        drop(processes);
        // Exit was observed in <0.8s, but Windows can retain the empty current directory briefly.
        // Reuse this suite's five-second exit bound and wait for the actual removal condition.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::remove_dir_all(&root) {
                Ok(()) => break,
                Err(error) if error.raw_os_error() == Some(32) && Instant::now() < deadline => {
                    std::thread::yield_now();
                }
                Err(error) => panic!(
                    "native DPK fixture {} remains in use: {error}",
                    root.display()
                ),
            }
        }
        assert_eq!(
            (
                visible.status.code(),
                launched["data"][0]["window"].as_str()
            ),
            (Some(0), Some("native")),
            "positional DPK opens the same native viewer outside a repository"
        );
    }
    assert_eq!(
        (run.status.code(), receipt["error"].as_str()),
        (
            Some(1),
            Some("soda: captured native vdiff does not support viewerless -w.")
        ),
        "positional DPK must enter the same native captured route as file/stdin input"
    );
}

#[test]
fn vdiff_dpk_refuses_export_without_mutating_the_archive() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-dpk-html-{}", Uuid::new_v4()));
    let output = root.join("review.html");
    {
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
        let original = fs::read(root.join("review.dpk")).expect("original DPK bytes");

        let run = Command::new(env!("CARGO_BIN_EXE_sd"))
            .args(["vdiff", "review.dpk", "-o", "review.html"])
            .current_dir(&root)
            .output()
            .expect("write offline DPK HTML");
        assert!(
            !run.status.success(),
            "removed offline DPK export unexpectedly succeeded: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: Value = serde_json::from_slice(&run.stdout).expect("export refusal JSON");
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["command"], "vdiff");
        assert!(envelope["error"]
            .as_str()
            .expect("export refusal")
            .contains("export"));
        assert!(
            !output.exists(),
            "removed export must not create an artifact"
        );
        assert_eq!(
            fs::read(root.join("review.dpk")).expect("retained DPK"),
            original
        );
    };
    fs::remove_dir_all(root).expect("remove offline DPK fixture");
}

#[test]
fn vdiff_captured_file_refuses_export_without_mutating_the_capture() {
    let id = Uuid::new_v4();
    let input = std::env::temp_dir().join(format!("soda-vdiff-{id}.json"));
    let output = std::env::temp_dir().join(format!("soda-vdiff-{id}.html"));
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
        let original = fs::read(&input).expect("original captured bytes");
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
            !run.status.success(),
            "removed captured export unexpectedly succeeded: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: Value = serde_json::from_slice(&run.stdout).expect("export refusal JSON");
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["command"], "vdiff");
        assert!(envelope["error"]
            .as_str()
            .expect("export refusal")
            .contains("export"));
        assert!(
            !output.exists(),
            "removed export must not create an artifact"
        );
        assert_eq!(fs::read(&input).expect("retained capture"), original);
    };
    fs::remove_file(&input).expect("remove captured fixture");
    if output.exists() {
        fs::remove_file(&output).expect("remove HTML artifact");
    }
}

#[test]
fn vdiff_captured_stdin_refuses_export_without_creating_an_artifact() {
    let output = std::env::temp_dir().join(format!("soda-vdiff-{}.html", Uuid::new_v4()));
    {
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
            !run.status.success(),
            "removed stdin export unexpectedly succeeded: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: serde_json::Value =
            serde_json::from_slice(&run.stdout).expect("parse export refusal");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["ok"], false);
        assert!(envelope["error"]
            .as_str()
            .expect("export refusal")
            .contains("export"));
        assert!(
            !output.exists(),
            "removed export must not create an artifact"
        );
    };
    if output.exists() {
        fs::remove_file(&output).expect("remove HTML artifact");
    }
}

#[test]
fn vdiff_captured_file_obeys_platform_window_contract() {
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
        assert_eq!(run.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&run.stdout).expect("native rejection JSON");
        assert_eq!(error["ok"], false);
        assert_eq!(
            error["error"],
            if cfg!(windows) {
                "soda: captured native vdiff does not support viewerless -w."
            } else {
                "soda: captured native vdiff is unsupported on this platform until a native port is available. Windows is required."
            }
        );
        assert!(
            !root.join(".sd").exists(),
            "refusal must not create a worker session"
        );
    };
    if root.exists() {
        fs::remove_dir_all(root).expect("remove captured file fixture");
    }
}

#[test]
fn vdiff_captured_stdin_obeys_platform_window_contract() {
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
        assert_eq!(run.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&run.stdout).expect("native rejection JSON");
        assert_eq!(error["ok"], false);
        assert_eq!(
            error["error"],
            if cfg!(windows) {
                "soda: captured native vdiff does not support viewerless -w."
            } else {
                "soda: captured native vdiff is unsupported on this platform until a native port is available. Windows is required."
            }
        );
        assert!(
            !root.join(".sd").exists(),
            "refusal must not create a worker session"
        );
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

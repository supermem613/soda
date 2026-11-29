use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{json, Value};
use uuid::Uuid;

fn captured_diff() -> Value {
    json!({
        "ok": true,
        "command": "diff",
        "data": [
            { "kind": "meta", "head": "abc123" },
            {
                "kind": "file",
                "path": "hello.txt",
                "action": "edit",
                "cl": "default",
                "diff": "@@ -1 +1 @@\n-old\n+new\n",
                "additions": 1,
                "deletions": 1,
                "oldContent": "old\n",
                "newContent": "new\n"
            },
            {
                "kind": "file",
                "path": "new.txt",
                "action": "add",
                "cl": "feature",
                "diff": "@@ -0,0 +1 @@\n+new\n",
                "additions": 1,
                "deletions": 0,
                "newContent": "new\n"
            }
        ]
    })
}

fn expected_text() -> &'static str {
    "sd tdiff\nhead abc123\n\n> M hello.txt [default]\n@@ -1,1 +1,1 @@\n-old\n+new\n\n> A new.txt [feature]\n@@ -0,0 +1 @@\n+new\n\nread-only non-interactive output\n"
}

#[test]
fn tdiff_captured_stdin_matches_typescript_text() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["tdiff", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Rust sd should start");
    serde_json::to_writer(
        child.stdin.as_mut().expect("stdin should be available"),
        &captured_diff(),
    )
    .expect("fixture should serialize");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("Rust sd should finish");

    assert!(output.status.success(), "captured TDiff should succeed");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected_text());
}

#[test]
fn tdiff_captured_file_matches_typescript_text() {
    let path = std::env::temp_dir().join(format!("soda-tdiff-{}.json", Uuid::new_v4()));
    let cwd = std::env::temp_dir();
    let result = {
        fs::write(&path, captured_diff().to_string()).expect("fixture should be written");
        crate::support::native_cli::run_in_process_output(
            &cwd,
            &cwd,
            ["tdiff", "-p", path.to_str().expect("UTF-8 fixture path")],
        )
    };
    fs::remove_file(&path).expect("fixture should be removed");

    assert!(result.status.success(), "captured TDiff should succeed");
    assert_eq!(String::from_utf8(result.stdout).unwrap(), expected_text());
}

#[test]
fn tdiff_invalid_captured_input_reports_an_error() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sd"))
        .args(["tdiff", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Rust sd should start");
    child
        .stdin
        .take()
        .expect("stdin should be available")
        .write_all(b"not json")
        .expect("invalid input should be written");
    let output = child.wait_with_output().expect("Rust sd should finish");
    let envelope: Value =
        serde_json::from_slice(&output.stdout).expect("sd should return a JSON error envelope");

    assert_eq!(envelope["command"], "tdiff");
    assert!(envelope["error"]
        .as_str()
        .expect("error message")
        .contains("cannot parse sd diff JSON from stdin"));
    assert!(!output.status.success(), "invalid input should fail");
}

#[test]
fn tdiff_text_sanitizes_terminal_controls_and_keeps_empty_diff_line() {
    let records = vec![
        json!({"kind": "meta", "head": "ab\u{1b}[31mcd"}),
        json!({
            "kind": "file",
            "path": "hello\u{202e}.txt",
            "cl": "default",
            "action": "rename",
            "diff": "+new\n"
        }),
    ];

    assert_eq!(
        soda_rs::review_tdiff::render_review_text(&records).unwrap(),
        "sd tdiff\nhead ab[31mcd\n\n> R hello.txt [default]\n+new\n\nread-only non-interactive output\n"
    );
}

#[test]
fn tdiff_text_renders_merge_records() {
    let records = vec![
        json!({"kind": "merge", "path": "conflict.txt", "unresolved": 2}),
        json!({"kind": "mergeChunk", "status": "unresolved", "chunk": "hunk-1"}),
    ];

    assert_eq!(
        soda_rs::review_tdiff::render_review_text(&records).unwrap(),
        "sd tdiff\n\n> conflict conflict.txt (2 unresolved)\n> unresolved hunk-1\nread-only non-interactive output\n"
    );
}

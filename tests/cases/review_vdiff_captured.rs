use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use soda_rs::dpk::{self, DpkAction, DpkFileType, DpkManifest, DpkPayloads, DpkRecord};
use uuid::Uuid;

const RETIREMENT_ERROR: &str = "soda: vdiff -o static HTML export has been removed. Remove -o <file> to open the viewer; captured JSON (-p/-i) and DPK inputs remain supported. Use sd diff for JSON capture.";
const OUTPUT_SENTINEL: &[u8] = b"existing static output sentinel";

#[test]
fn default_vdiff_requires_a_workspace_before_opening_a_viewer() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-default-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create default review fixture");
    git2::Repository::init(&root).expect("initialize Git fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_sd"))
        .current_dir(&root)
        .env("SODA_HOME", &root)
        .arg("vdiff")
        .output()
        .expect("run default vdiff");
    assert_eq!(output.status.code(), Some(1));
    let expected = if cfg!(windows) {
        "not a soda workspace"
    } else {
        "native vdiff requires Windows"
    };
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(expected),
        "unexpected default vdiff error: {}",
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
            DpkPayloads::new(Some(b"before\n".to_vec()), Some(b"after\n".to_vec()), None),
        )],
    );
    dpk::write_archive(&root.join("review.dpk"), &archive).expect("write DPK fixture");
    fs::write(&output, OUTPUT_SENTINEL).expect("prewrite static output sentinel");

    let run = crate::support::native_cli::run_in_process_output(
        &root,
        &root,
        ["vdiff", "review.dpk", "-o", "review.html"],
    );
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
        let run = crate::support::native_cli::run_in_process_output(
            &root,
            &root,
            ["vdiff", "-p", "diff.json", "-o", "review.html"],
        );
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
fn malformed_captured_file_fails_before_worker_handoff() {
    let root =
        std::env::temp_dir().join(format!("soda-vdiff-malformed-capture-{}", Uuid::new_v4()));
    {
        fs::create_dir_all(&root).expect("create malformed captured fixture");
        fs::write(root.join("diff.json"), "{not json").expect("write malformed captured fixture");
        let run = crate::support::native_cli::run_in_process_output(
            &root,
            &root,
            ["vdiff", "-p", "diff.json", "-w"],
        );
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

#[test]
fn vdiff_accepts_dash_prefixed_dpk_after_end_of_options() {
    let root = std::env::temp_dir().join(format!("soda-vdiff-end-of-options-{}", Uuid::new_v4()));
    fs::create_dir_all(&root).expect("create end-of-options DPK fixture");
    let archive = DpkManifest::new(
        "soda",
        "review",
        "client",
        1_757_000_000,
        vec!["end of options review".to_owned()],
        vec![DpkRecord::new(
            1,
            DpkAction::Edit,
            DpkFileType::Text,
            "//depot/tracked.txt",
            1,
            "tracked.txt",
            DpkPayloads::new(Some(b"before\n".to_vec()), Some(b"after\n".to_vec()), None),
        )],
    );
    dpk::write_archive(&root.join("-dash.dpk"), &archive).expect("write dash-prefixed DPK fixture");

    let run = crate::support::native_cli::run_in_process_output(
        &root,
        &root,
        ["vdiff", "-w", "--", "-dash.dpk"],
    );
    fs::remove_dir_all(&root).expect("remove end-of-options DPK fixture");

    if cfg!(windows) {
        assert_eq!(
            run.status.code(),
            Some(0),
            "expected success after --: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: Value = serde_json::from_slice(&run.stdout).expect("parse vdiff envelope");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["ok"], true);
        assert_eq!(envelope["data"][0]["window"], "native");
        assert_eq!(envelope["data"][0]["source"], "captured");
    } else {
        assert_eq!(run.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&run.stdout).contains("native vdiff requires Windows"));
    }
}

#[test]
fn vdiff_register_and_unregister_reject_invalid_combinations() {
    let cwd = std::env::current_dir().expect("current directory");
    let cases: &[(&[&str], &str)] = &[
        (&["vdiff", "-r", "-u"], "cannot be combined"),
        (&["vdiff", "-r", "-r"], "may be specified only once"),
        (&["vdiff", "-u", "-u"], "may be specified only once"),
        (&["vdiff", "-r", "review.dpk"], "cannot be combined"),
        (&["vdiff", "-u", "-w"], "cannot be combined"),
        (&["vdiff", "-r", "--", "review.dpk"], "cannot be combined"),
    ];
    for (args, expected_error) in cases {
        let run = crate::support::native_cli::run_in_process_output(&cwd, &cwd, *args);
        assert_eq!(
            run.status.code(),
            Some(1),
            "expected failure for {args:?}: {}",
            String::from_utf8_lossy(&run.stdout)
        );
        let envelope: Value =
            serde_json::from_slice(&run.stdout).expect("parse vdiff invalid-combination envelope");
        assert_eq!(envelope["command"], "vdiff");
        assert_eq!(envelope["ok"], false);
        let error = envelope["error"].as_str().expect("error text");
        assert!(
            error.contains(expected_error),
            "for {args:?}, expected '{expected_error}' in '{error}'"
        );
    }
}

#[cfg(windows)]
#[test]
fn sd_executable_embeds_windows_icon_resource() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_sd"));
    let has_icon = soda_windows::dpk_association::executable_has_embedded_icon(exe)
        .expect("query embedded Windows icon count on sd.exe");
    assert!(
        has_icon,
        "expected sd.exe ({}) to embed a Windows icon resource for DefaultIcon",
        exe.display()
    );
}

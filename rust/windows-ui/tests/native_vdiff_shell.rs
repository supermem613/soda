#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;

use serde_json::Value;
use windows::core::Result;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetMenu, GetWindowThreadProcessId, PostMessageW,
    SendMessageW, WM_CLOSE, WM_COMMAND,
};

#[derive(Default)]
struct Observation {
    pid: u32,
    frame: Option<HWND>,
    classes: Vec<String>,
    has_menu: bool,
}

struct OwnedViewer(HANDLE);
impl Drop for OwnedViewer {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT {
                TerminateProcess(self.0, 1).expect("stop only the owned test viewer");
                assert_eq!(WaitForSingleObject(self.0, 10_000), WAIT_OBJECT_0);
            }
            CloseHandle(self.0).expect("close owned viewer handle");
        }
    }
}

unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let observation = &mut *(data.0 as *mut Observation);
        let mut name = [0u16; 256];
        let size = GetClassNameW(hwnd, &mut name);
        observation
            .classes
            .push(String::from_utf16_lossy(&name[..size.max(0) as usize]));
        true.into()
    }
}

unsafe extern "system" fn top(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let observation = &mut *(data.0 as *mut Observation);
        if pid == observation.pid {
            let mut name = [0u16; 256];
            let size = GetClassNameW(hwnd, &mut name);
            if String::from_utf16_lossy(&name[..size.max(0) as usize]) == "SodaNativeReview" {
                observation.frame = Some(hwnd);
                observation.has_menu = !GetMenu(hwnd).is_invalid();
                let _ = EnumChildWindows(Some(hwnd), Some(child), data);
            }
        }
        true.into()
    }
}

fn check_public_capture(stdin: bool) -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let executable = rust.join("target").join("debug").join("sd.exe");
    let fixture = rust
        .join("tests")
        .join("fixtures")
        .join("shared-core")
        .join("diff-one.capture.json");
    let mut command = Command::new(&executable);
    if stdin {
        command.args(["vdiff", "-i"]);
    } else {
        command.args(["vdiff", "-p"]).arg(&fixture);
    }
    command
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() });
    let mut child = command
        .spawn()
        .expect("build sd with cargo build --bin sd before this test");
    if stdin {
        child
            .stdin
            .take()
            .expect("captured stdin")
            .write_all(&std::fs::read(&fixture).expect("committed capture"))
            .expect("write capture");
    }
    let run = child.wait_with_output().expect("public launcher result");
    assert!(
        run.status.success(),
        "public launcher: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: Value = serde_json::from_slice(&run.stdout).expect("public launch JSON");
    let details = &receipt["data"][0];
    let pid = details["viewerPid"]
        .as_u64()
        .expect("native process receipt") as u32;
    let mut observation = Observation {
        pid,
        ..Default::default()
    };
    unsafe {
        let process = OwnedViewer(OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            false,
            pid,
        )?);
        EnumWindows(Some(top), LPARAM(&mut observation as *mut _ as isize))?;
        if let Some(frame) = observation.frame {
            // Exercise the actual menu command. WM_CLOSE applies only to this receipt's owned frame.
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(1)), Some(LPARAM(0)));
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        }
        // Initial shell admission measured <0.8 s. Reuse the launcher ten-second watchdog.
        let status = WaitForSingleObject(process.0, 10_000);
        assert_eq!(
            status, WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    assert_eq!(details["window"], "native");
    assert!(details["sessionId"].is_null(), "captured viewer is offline");
    assert!(observation.has_menu);
    assert!(observation
        .classes
        .iter()
        .any(|class| class == "SysTreeView32"));
    assert!(observation
        .classes
        .iter()
        .any(|class| class == "ToolbarWindow32"));
    assert!(observation
        .classes
        .iter()
        .any(|class| class == "SodaNativeDiffPane"));
    Ok(())
}

#[test]
fn public_captured_file_and_stdin_open_native_controls_and_exit_after_close() -> Result<()> {
    check_public_capture(false)?;
    check_public_capture(true)
}

#[test]
fn readiness_failure_cleans_windows_classes_and_userdata_before_reuse() {
    for message in ["first readiness failure", "second readiness failure"] {
        let _desktop = test_resource::ActiveDesktop::reserve()
            .expect("direct readiness-test activation and destruction reservation");
        let error = soda_windows_ui::run(Vec::new(), || Err(message.to_owned()), |_| Ok(()))
            .expect_err("readiness failure must reach caller");
        assert!(error.contains(message), "original startup error: {error}");
    }
}

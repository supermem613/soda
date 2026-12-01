#![cfg(windows)]

use crate::test_resource;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use windows::core::Result;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL,
};
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GetClassNameW, GetMenu, GetMenuItemCount, GetMenuItemID,
    GetMenuStringW, GetSubMenu, GetWindowRect, GetWindowThreadProcessId, IsZoomed, MoveWindow,
    PostMessageW, SendMessageW, ShowWindow, SystemParametersInfoW, MF_BYPOSITION, SPI_GETWORKAREA,
    SW_MAXIMIZE, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WM_CLOSE, WM_COMMAND,
};

struct ThreadDpi(DPI_AWARENESS_CONTEXT);

impl ThreadDpi {
    fn per_monitor_v2() -> Self {
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        assert!(
            !previous.0.is_null(),
            "physical-coordinate test thread DPI awareness"
        );
        Self(previous)
    }
}

impl Drop for ThreadDpi {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

struct TempHome(PathBuf);

impl TempHome {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "soda-vdiff-shell-{label}-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create isolated test home");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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
    let home = TempHome::new(if stdin { "stdin" } else { "file" });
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
    command
        .arg("-g")
        .arg(format!("profile.home={}", home.path().display()));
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
        let error = soda_windows::run(Vec::new(), || Err(message.to_owned()), |_| Ok(()))
            .expect_err("readiness failure must reach caller");
        assert!(error.contains(message), "original startup error: {error}");
    }
}

fn launch_captured_with_home(home: &Path) -> Result<(OwnedViewer, HWND)> {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let executable = rust.join("target").join("debug").join("sd.exe");
    let fixture = rust
        .join("tests")
        .join("fixtures")
        .join("shared-core")
        .join("diff-one.capture.json");
    let run = Command::new(&executable)
        .arg("-g")
        .arg(format!("profile.home={}", home.display()))
        .args(["vdiff", "-p"])
        .arg(&fixture)
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .output()
        .expect("build sd with cargo build --bin sd before this test");
    assert!(
        run.status.success(),
        "public launcher: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: Value = serde_json::from_slice(&run.stdout).expect("public launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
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
        let frame = observation.frame.expect("native vdiff frame");
        Ok((process, frame))
    }
}

unsafe fn find_view_menu_command(frame: HWND, expected_label: &str) -> Option<usize> {
    let view = GetSubMenu(GetMenu(frame), 2);
    let count = GetMenuItemCount(Some(view));
    for position in 0..count {
        let mut buffer = [0u16; 128];
        let len = GetMenuStringW(view, position as u32, Some(&mut buffer), MF_BYPOSITION);
        let text = String::from_utf16_lossy(&buffer[..len.max(0) as usize]).replace('&', "");
        if text == expected_label {
            return Some(GetMenuItemID(view, position) as usize);
        }
    }
    None
}

#[test]
fn vdiff_remembers_position_between_runs_and_resets_from_view_menu() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let _dpi = ThreadDpi::per_monitor_v2();
    let home = TempHome::new("window-position");

    let mut work_area = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut work_area as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )?;
    }
    let work_w = work_area.right - work_area.left;
    let work_h = work_area.bottom - work_area.top;
    let target_w = 880.min(work_w - 40).max(400);
    let target_h = 620.min(work_h - 40).max(320);
    let target_x = work_area.left + 75.min((work_w - target_w).max(0));
    let target_y = work_area.top + 65.min((work_h - target_h).max(0));

    {
        let (process, frame) = launch_captured_with_home(home.path())?;
        unsafe {
            MoveWindow(frame, target_x, target_y, target_w, target_h, true)?;
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            assert_eq!(
                WaitForSingleObject(process.0, 10_000),
                WAIT_OBJECT_0,
                "first viewer must exit cleanly after WM_CLOSE"
            );
        }
    }

    let placement_file = home.path().join(".sd").join("vdiff-window.json");
    assert!(
        placement_file.is_file(),
        "closing sd vdiff must write {}",
        placement_file.display()
    );

    {
        let (process, frame) = launch_captured_with_home(home.path())?;
        let mut reopened = RECT::default();
        let reset_command = unsafe {
            GetWindowRect(frame, &mut reopened)?;
            find_view_menu_command(frame, "Reset position\tCtrl+Shift+R")
        };
        assert_eq!(
            (
                reopened.left,
                reopened.top,
                reopened.right - reopened.left,
                reopened.bottom - reopened.top,
            ),
            (target_x, target_y, target_w, target_h),
            "reopened sd vdiff must restore saved position and size"
        );
        let reset_command = reset_command.expect("View menu must expose Reset position");

        let mut after_reset = RECT::default();
        let zoomed_after_reset = unsafe {
            let _ = ShowWindow(frame, SW_MAXIMIZE);
            SendMessageW(
                frame,
                WM_COMMAND,
                Some(WPARAM(reset_command)),
                Some(LPARAM(0)),
            );
            GetWindowRect(frame, &mut after_reset)?;
            let zoomed = IsZoomed(frame).as_bool();
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            assert_eq!(
                WaitForSingleObject(process.0, 10_000),
                WAIT_OBJECT_0,
                "second viewer must exit cleanly after WM_CLOSE"
            );
            zoomed
        };

        let expected_w = 1361.min(work_w);
        let expected_h = 944.min(work_h);
        let expected_x = work_area.left + (work_w - expected_w) / 2;
        let expected_y = work_area.top + (work_h - expected_h) / 2;
        assert!(
            !zoomed_after_reset,
            "Reset position must unmaximize the window"
        );
        assert_eq!(
            (
                after_reset.left,
                after_reset.top,
                after_reset.right - after_reset.left,
                after_reset.bottom - after_reset.top,
            ),
            (expected_x, expected_y, expected_w, expected_h),
            "Reset position must center the default frame inside the primary work area"
        );
    }

    Ok(())
}

#[test]
fn vdiff_clamps_offscreen_saved_position_and_restores_maximized_state() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let _dpi = ThreadDpi::per_monitor_v2();
    let home = TempHome::new("window-offscreen-max");
    let placement_file = home.path().join(".sd").join("vdiff-window.json");
    std::fs::create_dir_all(placement_file.parent().expect("placement parent"))
        .expect("create .sd directory");
    std::fs::write(
        &placement_file,
        r#"{"version":1,"x":50000,"y":50000,"width":820,"height":580,"maximized":false}"#,
    )
    .expect("write off-screen saved placement");

    {
        let (process, frame) = launch_captured_with_home(home.path())?;
        let mut clamped = RECT::default();
        let monitor_work = unsafe {
            GetWindowRect(frame, &mut clamped)?;
            let monitor = MonitorFromRect(&clamped, MONITOR_DEFAULTTONULL);
            assert!(
                !monitor.is_invalid(),
                "clamped window must intersect a real connected monitor: {clamped:?}"
            );
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            assert!(
                GetMonitorInfoW(monitor, &mut info).as_bool(),
                "monitor info for clamped window"
            );
            let _ = ShowWindow(frame, SW_MAXIMIZE);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            assert_eq!(
                WaitForSingleObject(process.0, 10_000),
                WAIT_OBJECT_0,
                "clamped viewer must exit cleanly after WM_CLOSE"
            );
            info.rcWork
        };
        assert!(
            clamped.left >= monitor_work.left
                && clamped.top >= monitor_work.top
                && clamped.right <= monitor_work.right
                && clamped.bottom <= monitor_work.bottom,
            "off-screen saved placement must clamp back into visible work area: {clamped:?} vs {monitor_work:?}"
        );
    }

    let saved: Value = serde_json::from_slice(
        &std::fs::read(&placement_file).expect("read saved maximized placement"),
    )
    .expect("parse saved placement JSON");
    assert_eq!(
        saved["maximized"],
        Value::Bool(true),
        "closing a maximized viewer must persist maximized=true"
    );

    {
        let (process, frame) = launch_captured_with_home(home.path())?;
        let reopened_zoomed = unsafe {
            let zoomed = IsZoomed(frame).as_bool();
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            assert_eq!(
                WaitForSingleObject(process.0, 10_000),
                WAIT_OBJECT_0,
                "reopened maximized viewer must exit cleanly after WM_CLOSE"
            );
            zoomed
        };
        assert!(
            reopened_zoomed,
            "reopening sd vdiff with maximized=true must restore a maximized frame"
        );
    }

    Ok(())
}

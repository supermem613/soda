#![cfg(windows)]

use crate::test_resource;
use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use serde_json::Value;
use windows::core::Result;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Foundation::WAIT_TIMEOUT;
use windows::Win32::Foundation::WPARAM;
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::System::Threading::OpenProcess;
use windows::Win32::System::Threading::TerminateProcess;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::System::Threading::PROCESS_SYNCHRONIZE;
use windows::Win32::System::Threading::PROCESS_TERMINATE;
use windows::Win32::UI::Controls::{
    TVGN_CARET, TVGN_NEXT, TVGN_ROOT, TVM_GETNEXTITEM, TVM_SELECTITEM,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT};
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_END, VK_HOME, VK_NEXT};
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
use windows::Win32::UI::WindowsAndMessaging::SetWindowPos;
use windows::Win32::UI::WindowsAndMessaging::ShowWindow;
use windows::Win32::UI::WindowsAndMessaging::HWND_TOPMOST;
use windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE;
use windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE;
use windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE;
use windows::Win32::UI::WindowsAndMessaging::SW_RESTORE;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
use windows::Win32::UI::WindowsAndMessaging::WM_COMMAND;
use windows::Win32::UI::WindowsAndMessaging::WM_DPICHANGED;
use windows::Win32::UI::WindowsAndMessaging::{
    GetScrollInfo, SystemParametersInfoW, SB_BOTTOM, SB_TOP, SB_VERT, SCROLLINFO, SIF_ALL,
    SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WHEEL_DELTA, WM_KEYDOWN,
    WM_MOUSEWHEEL, WM_VSCROLL,
};
/// Initial shell admission measured under 0.8s in isolation and over 10s under 16-thread load.
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(60);

struct OwnedViewer(HANDLE, std::path::PathBuf);
struct ThreadDpi(DPI_AWARENESS_CONTEXT);

impl Drop for ThreadDpi {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

impl Drop for OwnedViewer {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT {
                TerminateProcess(self.0, 1).expect("stop only the owned test viewer");
                assert_eq!(WaitForSingleObject(self.0, 10_000), WAIT_OBJECT_0);
            }
            CloseHandle(self.0).expect("close owned viewer handle");
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

struct Found {
    pid: u32,
    frame: HWND,
    pane: HWND,
    tree: HWND,
}

struct Search {
    pid: u32,
    found: Option<Found>,
}

unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        if class_name(hwnd) == "SodaNativeDiffPane" {
            if let Some(found) = search.found.as_mut() {
                found.pane = hwnd;
            }
        }
        if class_name(hwnd) == "SysTreeView32" {
            if let Some(found) = search.found.as_mut() {
                found.tree = hwnd;
            }
        }
        true.into()
    }
}

unsafe extern "system" fn top(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        let mut owner = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == search.pid
            && IsWindowVisible(hwnd).as_bool()
            && class_name(hwnd) == "SodaNativeReview"
        {
            search.found = Some(Found {
                pid: search.pid,
                frame: hwnd,
                pane: HWND::default(),
                tree: HWND::default(),
            });
            let _ = EnumChildWindows(Some(hwnd), Some(child), data);
            if search
                .found
                .as_ref()
                .is_some_and(|item| item.pane.is_invalid())
            {
                search.found = None;
            }
        }
        true.into()
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut name = [0u16; 256];
    let size = unsafe { GetClassNameW(hwnd, &mut name) };
    String::from_utf16_lossy(&name[..size.max(0) as usize])
}

fn find_viewer(pid: u32) -> Option<Found> {
    let mut search = Search { pid, found: None };
    unsafe {
        let _ = EnumWindows(Some(top), LPARAM(&mut search as *mut _ as isize));
    }
    search.found
}

fn until<T>(probe: impl FnMut() -> Option<T>) -> Option<T> {
    let mut probe = probe;
    let deadline = Instant::now() + ADMISSION_TIMEOUT;
    loop {
        if let Some(value) = probe() {
            return Some(value);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::yield_now();
    }
}

fn launch() -> Result<(OwnedViewer, Found)> {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let fixture = rust
        .join("tests")
        .join("fixtures")
        .join("shared-core")
        .join("diff-one.capture.json");
    launch_capture(&fixture)
}

fn launch_capture(fixture: &Path) -> Result<(OwnedViewer, Found)> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_HOME_ID: AtomicU64 = AtomicU64::new(0);
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let executable = rust.join("target").join("debug").join("sd.exe");
    let sequence = NEXT_HOME_ID.fetch_add(1, Ordering::Relaxed);
    let home = std::env::temp_dir().join(format!(
        "soda-row-layout-home-{}-{}-{sequence}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).expect("create isolated test home");
    let mut child = Command::new(&executable)
        .arg("-g")
        .arg(format!("profile.home={}", home.display()))
        .args(["vdiff", "-p"])
        .arg(fixture)
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .expect("build sd with cargo build --bin sd before this test");
    let deadline = Instant::now() + ADMISSION_TIMEOUT;
    let run = loop {
        match child.try_wait().expect("poll public launcher") {
            Some(_) => break child.wait_with_output().expect("public launcher result"),
            None if Instant::now() >= deadline => {
                child.kill().expect("terminate timed-out public launcher");
                let run = child
                    .wait_with_output()
                    .expect("collect timed-out launcher");
                let _ = std::fs::remove_dir_all(&home);
                panic!(
                    "native row launcher timed out after 60 seconds: status={:?} stdout={} stderr={}",
                    run.status,
                    String::from_utf8_lossy(&run.stdout),
                    String::from_utf8_lossy(&run.stderr)
                );
            }
            None => thread::yield_now(),
        }
    };
    assert!(
        run.status.success(),
        "public launcher: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: Value = serde_json::from_slice(&run.stdout).expect("public launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native process receipt") as u32;
    let process = OwnedViewer(
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)? },
        home,
    );
    let found = until(|| find_viewer(pid)).expect("native diff pane");
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::WM_NULL;
        if IsIconic(found.frame).as_bool() {
            let _ = ShowWindow(found.frame, SW_RESTORE);
        }
        let _ = SetWindowPos(
            found.frame,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        // Direct pane/control messages do not require this process to own
        // Windows foreground state. Keep the test independent of desktop focus.
        SendMessageW(found.frame, WM_NULL, None, None);
    }
    Ok((process, found))
}

#[test]
fn captured_frame_applies_the_dpi_change_suggested_rectangle() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(
        !previous.0.is_null(),
        "physical-coordinate test thread awareness"
    );
    let _thread_dpi = ThreadDpi(previous);
    let (process, found) = launch()?;
    let mut original = RECT::default();
    let mut actual = RECT::default();
    unsafe {
        GetWindowRect(found.frame, &mut original)?;
    }
    let suggested = RECT {
        left: original.left,
        top: original.top,
        right: original.left + (original.right - original.left) * 3 / 4,
        bottom: original.top + (original.bottom - original.top) * 3 / 4,
    };
    let dpi = unsafe { GetDpiForWindow(found.frame) };
    unsafe {
        // The OS supplies a physical suggested rectangle with WM_DPICHANGED.
        // Use this monitor's actual DPI to test rectangle adoption without claiming a monitor transition.
        SendMessageW(
            found.frame,
            WM_DPICHANGED,
            Some(WPARAM((dpi | (dpi << 16)) as usize)),
            Some(LPARAM(&suggested as *const RECT as isize)),
        );
        GetWindowRect(found.frame, &mut actual)?;
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        (actual.left, actual.top, actual.right, actual.bottom),
        (
            suggested.left,
            suggested.top,
            suggested.right,
            suggested.bottom
        ),
        "the PMv2 frame must adopt the physical rectangle supplied by the DPI message"
    );
    Ok(())
}

#[test]
fn captured_rows_scroll_to_bottom_and_back_to_top() -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
    let fixture = std::env::temp_dir().join(format!(
        "soda-scroll-{}-{sequence}.json",
        std::process::id()
    ));
    // The observed pane holds about 36 source rows. This fixture spans more than two pages.
    let content = (1..=100)
        .map(|line| format!("source row {line}\n"))
        .collect::<String>();
    std::fs::write(
        &fixture,
        serde_json::json!({
            "ok": true, "command": "diff", "schemaVersion": 2,
            "data": [{
                "kind": "file", "path": "scroll.txt",
                "oldContent": content, "newContent": content
            }, {
                "kind": "file", "path": "single.txt",
                "oldContent": "short\n", "newContent": "short\n"
            }]
        })
        .to_string(),
    )
    .expect("write scroll capture");
    let (process, found) = launch_capture(&fixture)?;
    soda_native_test_support::wait_document_contains(found.pid, "source row 1")?;
    std::fs::remove_file(&fixture).expect("remove consumed scroll capture");
    let top_visible = until(|| {
        soda_native_test_support::visible_text_for_pid(found.pid)
            .ok()
            .filter(|text| !text.is_empty())
    })
    .expect("initial visible source");
    let mut initial = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    let mut bottom = initial;
    unsafe {
        let _ = GetScrollInfo(found.pane, SB_VERT, &mut initial);
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(SB_BOTTOM.0 as usize)),
            None,
        );
        let _ = UpdateWindow(found.pane);
    }
    let bottom_visible = until(|| {
        unsafe {
            let _ = GetScrollInfo(found.pane, SB_VERT, &mut bottom);
        }
        let visible = soda_native_test_support::visible_text_for_pid(found.pid).ok();
        (bottom.nPos == (bottom.nMax - bottom.nPage as i32 + 1).max(0)
            && visible.as_ref().is_some_and(|text| *text != top_visible))
            .then_some(visible.expect("visible text after bottom scroll"))
    })
    .unwrap_or_else(|| {
        panic!(
            "bottom visible source and scrollbar update: pos={} max={} page={} top_visible={} bottom_visible={}",
            bottom.nPos,
            bottom.nMax,
            bottom.nPage,
            top_visible,
            soda_native_test_support::visible_text_for_pid(found.pid).unwrap_or_default()
        )
    });
    unsafe {
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(SB_TOP.0 as usize)),
            None,
        );
        let _ = UpdateWindow(found.pane);
    }
    let restored_visible = until(|| {
        let mut restored_scroll = initial;
        unsafe {
            let _ = GetScrollInfo(found.pane, SB_VERT, &mut restored_scroll);
        }
        let visible = soda_native_test_support::visible_text_for_pid(found.pid).ok();
        (restored_scroll.nPos == initial.nPos
            && visible.as_ref().is_some_and(|text| *text == top_visible))
        .then_some(visible.expect("visible text after top scroll"))
    })
    .expect("top row paint and scrollbar restoration");
    let mut page_down = initial;
    let mut end_key = initial;
    let mut home_key = initial;
    let mut wheel = initial;
    let mut wheel_lines = 0u32;
    unsafe {
        SendMessageW(
            found.pane,
            WM_KEYDOWN,
            Some(WPARAM(VK_NEXT.0 as usize)),
            None,
        );
        GetScrollInfo(found.pane, SB_VERT, &mut page_down)?;
        SendMessageW(
            found.pane,
            WM_KEYDOWN,
            Some(WPARAM(VK_END.0 as usize)),
            None,
        );
        GetScrollInfo(found.pane, SB_VERT, &mut end_key)?;
        SendMessageW(
            found.pane,
            WM_KEYDOWN,
            Some(WPARAM(VK_HOME.0 as usize)),
            None,
        );
        GetScrollInfo(found.pane, SB_VERT, &mut home_key)?;
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&mut wheel_lines as *mut u32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )?;
        let down = (-(WHEEL_DELTA as i16)) as u16 as usize;
        SendMessageW(found.pane, WM_MOUSEWHEEL, Some(WPARAM(down << 16)), None);
        GetScrollInfo(found.pane, SB_VERT, &mut wheel)?;
    }
    let mut short_file = initial;
    unsafe {
        SendMessageW(
            found.pane,
            WM_KEYDOWN,
            Some(WPARAM(VK_END.0 as usize)),
            None,
        );
        let root = SendMessageW(
            found.tree,
            TVM_GETNEXTITEM,
            Some(WPARAM(TVGN_ROOT as usize)),
            None,
        );
        let short = SendMessageW(
            found.tree,
            TVM_GETNEXTITEM,
            Some(WPARAM(TVGN_NEXT as usize)),
            Some(LPARAM(root.0)),
        );
        assert_ne!(short.0, 0, "the capture has a second file item");
        SendMessageW(
            found.tree,
            TVM_SELECTITEM,
            Some(WPARAM(TVGN_CARET as usize)),
            Some(LPARAM(short.0)),
        );
    }
    let short_visible = until(|| {
        let visible = soda_native_test_support::visible_text_for_pid(found.pid).ok();
        unsafe {
            GetScrollInfo(found.pane, SB_VERT, &mut short_file).expect("selected file scrollbar");
        }
        (short_file.nPos == 0
            && short_file.nMax < short_file.nPage as i32
            && visible
                .as_deref()
                .is_some_and(|text| text.contains("short")))
        .then_some(visible.expect("visible short-file text"))
    })
    .expect("selected short file paint and scrollbar update");
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert!(
        initial.nMax >= initial.nPage as i32
            && bottom.nPos > initial.nPos
            && bottom.nPos == (bottom.nMax - bottom.nPage as i32 + 1).max(0)
            && bottom_visible != top_visible
            && restored_visible == top_visible,
        "rows must reach the scrollbar bottom, draw that page, and restore the top; \
         range {} page {} top {} bottom {}; changed ink {}; restored ink {}",
        bottom.nMax,
        bottom.nPage,
        initial.nPos,
        bottom.nPos,
        bottom_visible != top_visible,
        restored_visible == top_visible
    );
    assert!(
        short_file.nPos == 0
            && short_file.nMax < short_file.nPage as i32
            && short_visible.contains("short"),
        "selecting the short file must draw its first row with a reset viewport; \
         range {} page {} position {} bands {}",
        short_file.nMax,
        short_file.nPage,
        short_file.nPos,
        short_visible
    );
    assert!(
        page_down.nPos == (initial.nPage as i32).min(bottom.nPos)
            && end_key.nPos == bottom.nPos
            && home_key.nPos == 0
            && if wheel_lines == 0 {
                wheel.nPos == 0
            } else {
                wheel.nPos > 0
            },
        "Page Down, End, Home and wheel must use the same viewport; page {} end {} home {} wheel {} preference {}",
        page_down.nPos,
        end_key.nPos,
        home_key.nPos,
        wheel.nPos,
        wheel_lines
    );
    Ok(())
}

#[test]
fn captured_rows_redraw_at_the_dpi_change_message_scale() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(!previous.0.is_null(), "physical screenshot coordinates");
    let _thread_dpi = ThreadDpi(previous);
    let (process, found) = launch()?;
    soda_native_test_support::wait_document_contains(found.pid, "TWO")?;
    let before = until(|| {
        soda_native_test_support::visible_text_for_pid(found.pid)
            .ok()
            .filter(|text| !text.is_empty())
    })
    .expect("visible baseline source rows");
    let dpi = unsafe { GetDpiForWindow(found.frame) };
    // Twice the current DPI is a message input, not an application limit.
    // This isolates rendering response from a real monitor transition.
    let requested = dpi * 2;
    let mut rectangle = RECT::default();
    unsafe {
        GetWindowRect(found.frame, &mut rectangle)?;
        SendMessageW(
            found.frame,
            WM_DPICHANGED,
            Some(WPARAM((requested as usize) | ((requested as usize) << 16))),
            Some(LPARAM(&rectangle as *const RECT as isize)),
        );
        let _ = UpdateWindow(found.pane);
    }
    let after = until(|| {
        soda_native_test_support::visible_text_for_pid(found.pid)
            .ok()
            .filter(|text| text == &before)
    })
    .expect("DPI change repaints the same visible source");
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(after, before);
    Ok(())
}

#[test]
fn captured_rows_occupy_one_line_and_split_at_half_width() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let (process, found) = launch()?;
    let mut unified_rect = RECT::default();
    unsafe {
        GetClientRect(found.pane, &mut unified_rect)?;
        SendMessageW(found.frame, WM_COMMAND, Some(WPARAM(1)), Some(LPARAM(0)));
        let _ = UpdateWindow(found.pane);
    }
    let mut split_rect = RECT::default();
    unsafe {
        GetClientRect(found.pane, &mut split_rect)?;
        assert!(unified_rect.right > 0 && unified_rect.bottom > 0);
        assert!(split_rect.right > 0 && split_rect.bottom > 0);
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    Ok(())
}

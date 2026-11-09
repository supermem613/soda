#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use desktop_close_message as PostMessageW;
use serde_json::json;
use serde_json::Value;
use test_resource::ActiveDesktop;
use windows::core::w;
use windows::core::Result;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Foundation::HWND;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Foundation::RECT;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Foundation::WAIT_TIMEOUT;
use windows::Win32::Foundation::WPARAM;
use windows::Win32::Graphics::DirectWrite::DWriteCreateFactory;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;
use windows::Win32::Graphics::DirectWrite::DWRITE_FACTORY_TYPE_SHARED;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STYLE_NORMAL;
use windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT_NORMAL;
use windows::Win32::Graphics::DirectWrite::DWRITE_LINE_METRICS;
use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_METRICS;
use windows::Win32::System::Com::CoCreateInstance;
use windows::Win32::System::Com::CoInitializeEx;
use windows::Win32::System::Com::CoUninitialize;
use windows::Win32::System::Com::CLSCTX_INPROC_SERVER;
use windows::Win32::System::Com::COINIT_MULTITHREADED;
use windows::Win32::System::Threading::OpenProcess;
use windows::Win32::System::Threading::TerminateProcess;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::System::Threading::PROCESS_SYNCHRONIZE;
use windows::Win32::System::Threading::PROCESS_TERMINATE;
use windows::Win32::UI::Accessibility::CUIAutomation8;
use windows::Win32::UI::Accessibility::IUIAutomation;
use windows::Win32::UI::Accessibility::IUIAutomationElement;
use windows::Win32::UI::Accessibility::IUIAutomationTextPattern;
use windows::Win32::UI::Accessibility::IUIAutomationTextRange;
use windows::Win32::UI::Accessibility::TreeScope_Descendants;
use windows::Win32::UI::Accessibility::UIA_IsReadOnlyAttributeId;
use windows::Win32::UI::Accessibility::UIA_TextPatternId;
use windows::Win32::UI::Accessibility::{
    IUIAutomationScrollPattern, ScrollAmount_LargeIncrement, ScrollAmount_NoAmount,
    UIA_ScrollPatternId, UIA_ScrollPatternNoScroll, UIA_PATTERN_ID,
};
use windows::Win32::UI::Accessibility::{
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
    TextUnit_Document, TextUnit_Format, TextUnit_Line, TextUnit_Page, TextUnit_Paragraph,
    TextUnit_Word,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
use windows::Win32::UI::WindowsAndMessaging::EnumWindows;
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
use windows::Win32::UI::WindowsAndMessaging::WM_COMMAND;
use windows::Win32::UI::WindowsAndMessaging::{
    GetScrollInfo, SB_BOTTOM, SB_VERT, SCROLLINFO, SIF_PAGE, SIF_RANGE, WM_VSCROLL,
};

/// Unified labels are `"{number} {marker} {line}"`. The context marker is a space, so those rows contain three spaces.
/// The captured rows are context 1 `one`, delete 2 `two`, insert 2 `TWO`, and context 3 `three`.
const VISIBLE_LABELS: [&str; 4] = ["1   one", "2 - two", "2 + TWO", "3   three"];
/// Split draws every present span. Context rows have both spans, and this capture's old and new context text matches, so each context label is drawn twice. Delete and insert rows have one span.
const SPLIT_SIDE_COUNTS: [(&str, usize); 4] = [
    ("1   one", 2),
    ("2 - two", 1),
    ("2 + TWO", 1),
    ("3   three", 2),
];
/// Menu command id for Split / Unified. The frame handles `WM_COMMAND` with this id.
const SPLIT_COMMAND: usize = 1;
/// Drawn labels keep an embedded NUL and tab. Only a trailing CR or LF is removed.
const NUL_TAB_LABELS: [&str; 2] = ["1 - a\0\tb", "1 + a\0\tB"];
/// A tab with no embedded NUL is the part of that vector UIA can return.
const TAB_LABELS: [&str; 2] = ["1 - a\tb", "1 + a\tB"];
/// Initial shell admission measured under 0.8s. Reuse the launcher ten-second watchdog.
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(10);

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct OwnedViewer(HANDLE, u32, std::path::PathBuf);

impl OwnedViewer {
    fn assert_live(&self, frame: HWND, operation: &str) {
        unsafe {
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(frame, Some(&mut pid));
            if WaitForSingleObject(self.0, 0) != WAIT_TIMEOUT || thread == 0 || pid != self.1 {
                let mut exit = 0;
                let status =
                    windows::Win32::System::Threading::GetExitCodeProcess(self.0, &mut exit);
                let log = std::fs::read_to_string(&self.2);
                panic!("owned viewer unavailable before {operation}: receipt_pid={}; window_pid={pid}; thread={thread}; exit={exit:#x}; status={status:?}; log={log:?}", self.1);
            }
        }
    }
}

struct OwnedClient(std::process::Child);
impl Drop for OwnedClient {
    fn drop(&mut self) {
        // A failed handshake must not wait for a resource-blocked child. Stop
        // only this owned client, then reap it; the original test failure stays.
        if self
            .0
            .try_wait()
            .expect("query owned client exit")
            .is_none()
        {
            self.0
                .kill()
                .expect("stop only the owned failed-handshake client");
        }
        self.0.wait().expect("reap owned client on every exit path");
    }
}

impl Drop for OwnedViewer {
    fn drop(&mut self) {
        let _desktop = ActiveDesktop::reserve().expect("owned viewer cleanup reservation");
        unsafe {
            if WaitForSingleObject(self.0, 0) == WAIT_TIMEOUT {
                TerminateProcess(self.0, 1).expect("stop only the owned test viewer");
                assert_eq!(WaitForSingleObject(self.0, 10_000), WAIT_OBJECT_0);
            }
            CloseHandle(self.0).expect("close owned viewer handle");
        }
    }
}

struct Found {
    frame: HWND,
    pane: HWND,
}

struct Search {
    pid: u32,
    found: Option<Found>,
}

struct Probe {
    pane_class: String,
    pane_name: String,
    document: String,
    pattern_error: String,
    names: Vec<String>,
    names_error: String,
}

unsafe extern "system" fn child(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    unsafe {
        let search = &mut *(data.0 as *mut Search);
        if class_name(hwnd) == "SodaNativeDiffPane" {
            if let Some(found) = search.found.as_mut() {
                found.pane = hwnd;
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
                frame: hwnd,
                pane: HWND::default(),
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
        thread::sleep(Duration::from_millis(50));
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
    let _desktop = ActiveDesktop::reserve()?;
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let executable =
        candidate_executable().unwrap_or_else(|| rust.join("target").join("debug").join("sd.exe"));
    let child = Command::new(&executable)
        .args(["vdiff", "-p"])
        .arg(fixture)
        .current_dir(std::env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .expect("build sd with cargo build --bin sd before this test");
    let run = child.wait_with_output().expect("public launcher result");
    assert!(
        run.status.success(),
        "public launcher: {}",
        String::from_utf8_lossy(&run.stdout)
    );
    let receipt: Value = serde_json::from_slice(&run.stdout).expect("public launch JSON");
    let pid = receipt["data"][0]["viewerPid"]
        .as_u64()
        .expect("native process receipt") as u32;
    println!(
        "native-viewer-owned:{pid}:log={}",
        receipt["data"][0]["logPath"]
    );
    let process = OwnedViewer(
        unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE
                    | PROCESS_TERMINATE
                    | windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )?
        },
        pid,
        receipt["data"][0]["logPath"]
            .as_str()
            .expect("owned native log")
            .into(),
    );
    let found = until(|| find_viewer(pid)).expect("native diff pane");
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, SetForegroundWindow, WM_NULL,
        };
        if GetForegroundWindow() != found.frame {
            let activated = SetForegroundWindow(found.frame).as_bool();
            // SetForegroundWindow queues activation to another input queue.
            // One synchronous native queue fence, not a sleep or retry.
            SendMessageW(found.frame, WM_NULL, None, None);
            if !activated {
                // Reservation is not foreground permission. A real, authorized
                // caption click activates only this receipt-owned viewer through
                // normal Windows input routing; no input-queue attachment or
                // process-wide foreground permission grant.
                activate_owned_caption(&process, &found)?;
            }
        }
        assert_eq!(
            GetForegroundWindow(),
            found.frame,
            "positive receipt-owned foreground admission"
        );
    }
    Ok((process, found))
}

fn activate_owned_caption(process: &OwnedViewer, found: &Found) -> Result<()> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let _desktop = ActiveDesktop::reserve()?;
    process.assert_live(found.frame, "owned caption activation");
    struct RestoreZOrder(HWND);
    impl Drop for RestoreZOrder {
        fn drop(&mut self) {
            unsafe {
                SetWindowPos(
                    self.0,
                    Some(HWND_NOTOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
                .expect("restore only owned viewer non-topmost state");
            }
        }
    }
    unsafe {
        let previous_dpi = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        assert!(
            !previous_dpi.0.is_null(),
            "physical owned activation geometry"
        );
        let _dpi = SelectionDpi(previous_dpi);
        assert_eq!(
            GetWindowLongPtrW(found.frame, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0,
            0,
            "owned test viewer initially non-topmost"
        );
        let monitor = windows::Win32::Graphics::Gdi::MonitorFromWindow(
            found.frame,
            windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        );
        let mut monitor_info = windows::Win32::Graphics::Gdi::MONITORINFO {
            cbSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32,
            ..Default::default()
        };
        windows::Win32::Graphics::Gdi::GetMonitorInfoW(monitor, &mut monitor_info).ok()?;
        // A foreground viewer can remain above this frame despite topmost
        // style. Expose this owned caption at the measured monitor work-area
        // origin without changing any competing viewer or granting activation.
        SetWindowPos(
            found.frame,
            Some(HWND_TOPMOST),
            monitor_info.rcWork.left,
            monitor_info.rcWork.top,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        )?;
        let _zorder = RestoreZOrder(found.frame);
        SendMessageW(found.frame, WM_NULL, None, None);
        // Startup can still change frame geometry after HWND admission. Use
        // current physical compositor bounds on every ownership observation,
        // not one virtualizable rectangle retained across the whole wait.
        let mut rect = RECT::default();
        let mut point = POINT::default();
        let observed = until(|| {
            process.assert_live(found.frame, "owned caption exposure");
            windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                found.frame,
                windows::Win32::Graphics::Dwm::DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut rect as *mut RECT).cast(),
                std::mem::size_of::<RECT>() as u32,
            )
            .expect("current physical owned frame bounds");
            point = POINT {
                x: rect.left + (rect.right - rect.left) / 2,
                y: rect.top
                    + windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                        SM_CYCAPTION,
                        windows::Win32::UI::HiDpi::GetDpiForWindow(found.frame),
                    ) / 2,
            };
            let hit = WindowFromPhysicalPoint(point);
            if hit != found.frame && !hit.0.is_null() {
                let mut blocker = RECT::default();
                let mut frame = RECT::default();
                GetWindowRect(hit, &mut blocker).expect("measured caption obstruction");
                GetWindowRect(found.frame, &mut frame).expect("current owned window bounds");
                let top = frame.top + blocker.bottom - point.y;
                let minimum_height = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                    SM_CYMINTRACK,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(found.frame),
                );
                // Move only the owned viewer past the measured obstruction.
                // Keep its full frame on the work area and recheck the hit.
                if top > frame.top && monitor_info.rcWork.bottom - top >= minimum_height {
                    SetWindowPos(
                        found.frame,
                        Some(HWND_TOPMOST),
                        frame.left,
                        top,
                        frame.right - frame.left,
                        (frame.bottom - frame.top).min(monitor_info.rcWork.bottom - top),
                        SWP_NOACTIVATE,
                    )
                    .expect("expose only the owned caption below its obstruction");
                }
            }
            (hit == found.frame).then_some(hit)
        });
        let hit = observed.unwrap_or_else(|| WindowFromPhysicalPoint(point));
        let mut hit_pid = 0;
        GetWindowThreadProcessId(hit, Some(&mut hit_pid));
        assert_eq!(hit, found.frame, "activation click hits only receipt-owned caption: rect={rect:?}; point={point:?}; hit_pid={hit_pid}; hit_class={}; receipt_pid={}; visible={}; enabled={}; style={:#x}; exstyle={:#x}; foreground={:?}",
            class_name(hit), process.1, IsWindowVisible(found.frame).as_bool(),
            IsWindowEnabled(found.frame).as_bool(), GetWindowLongPtrW(found.frame, GWL_STYLE),
            GetWindowLongPtrW(found.frame, GWL_EXSTYLE), GetForegroundWindow());
        assert_eq!(
            SendMessageW(
                found.frame,
                WM_NCHITTEST,
                None,
                Some(LPARAM(
                    ((point.x as u16 as u32) | ((point.y as u16 as u32) << 16)) as isize
                ))
            )
            .0,
            HTCAPTION as isize,
            "owned activation gesture cannot click pane/menu/buttons"
        );
        let mut previous = POINT::default();
        GetPhysicalCursorPos(&mut previous)?;
        let terminal = POINT {
            x: if previous.x == point.x + 1 && previous.y == point.y {
                point.x - 1
            } else {
                point.x + 1
            },
            y: point.y,
        };
        assert_eq!(
            WindowFromPhysicalPoint(terminal),
            found.frame,
            "terminal move remains on owned caption"
        );
        let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        assert!(
            width > 1 && height > 1,
            "physical virtual desktop input geometry"
        );
        assert!(
            point.x >= left && point.x < left + width && point.y >= top && point.y < top + height,
            "owned caption is physically on desktop"
        );
        let normalize_x = |x| ((i64::from(x - left) * 65536 + 32768) / i64::from(width)) as i32;
        let dx = normalize_x(point.x);
        let dy = ((i64::from(point.y - top) * 65536 + 32768) / i64::from(height)) as i32;
        // SendInput queues events. Both events carry their own physical
        // coordinates: restoring a mutable cursor must never redirect a queued
        // button-down to another application.
        let input = [
            (point, MOUSEEVENTF_LEFTDOWN),
            (point, MOUSEEVENTF_LEFTUP),
            (terminal, MOUSE_EVENT_FLAGS(0)),
        ]
        .map(|(position, dw_flags)| INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: if position == point {
                        dx
                    } else {
                        normalize_x(position.x)
                    },
                    dy,
                    dwFlags: dw_flags
                        | MOUSEEVENTF_MOVE
                        | MOUSEEVENTF_ABSOLUTE
                        | MOUSEEVENTF_VIRTUALDESK,
                    ..Default::default()
                },
            },
        });
        let sent = SendInput(&input, std::mem::size_of::<INPUT>() as i32);
        assert_eq!(
            sent, 3,
            "owned down/up and terminal move delivered as one serial native input stream"
        );
        let mut final_cursor = POINT::default();
        let mut final_foreground = HWND::default();
        let mut final_info = GUITHREADINFO::default();
        until(|| {
            process.assert_live(found.frame, "owned activation completion");
            let mut cursor = POINT::default();
            GetPhysicalCursorPos(&mut cursor).ok()?;
            let thread = GetWindowThreadProcessId(found.frame, None);
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            GetGUIThreadInfo(thread, &mut info).ok()?;
            final_cursor = cursor;
            final_foreground = GetForegroundWindow();
            final_info = info;
            (GetForegroundWindow() == found.frame
                && cursor == terminal
                && info.hwndCapture.is_invalid()
                && info.hwndMoveSize.is_invalid())
            .then_some(())
        })
        .unwrap_or_else(|| panic!("ordinary caption input positively activates receipt-owned viewer: owned={:?}; foreground={final_foreground:?}; cursor={final_cursor:?}; terminal={terminal:?}; gui={final_info:?}", found.frame));
        SendMessageW(found.frame, WM_NULL, None, None);
        SetPhysicalCursorPos(previous.x, previous.y)?;
        println!("native-owned-caption-activated:{}", process.1);
    }
    Ok(())
}

unsafe fn desktop_close_message(
    hwnd: Option<HWND>,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Result<()> {
    assert_eq!(message, WM_CLOSE, "only owned close uses this helper");
    let _desktop = ActiveDesktop::reserve()?;
    // Keep implicit destruction/activation inside the reservation. Original
    // owned-PID final-exit assertions still run after this synchronous dispatch.
    unsafe {
        SendMessageW(
            hwnd.expect("owned frame"),
            message,
            Some(wparam),
            Some(lparam),
        )
    };
    Ok(())
}

fn bstr(value: Result<windows::core::BSTR>, label: &str) -> String {
    value
        .map(|item| item.to_string())
        .unwrap_or_else(|error| format!("<{label} {error}>"))
}

fn document_text(pane: &IUIAutomationElement) -> (String, String) {
    let pattern =
        match unsafe { pane.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) } {
            Ok(pattern) => pattern,
            Err(error) => {
                // GetCurrentPattern returns S_OK and a null object when the control does not support the pattern.
                let detail = if error.code().is_ok() {
                    "TextPattern is not supported (null pattern, S_OK)".to_owned()
                } else {
                    format!("TextPattern: {error}")
                };
                return (String::new(), detail);
            }
        };
    let range = match unsafe { pattern.DocumentRange() } {
        Ok(range) => range,
        Err(error) => return (String::new(), format!("DocumentRange: {error}")),
    };
    match unsafe { range.GetText(-1) } {
        Ok(text) => (text.to_string(), String::new()),
        Err(error) => (String::new(), format!("GetText: {error}")),
    }
}

fn descendant_names(
    automation: &IUIAutomation,
    frame: &IUIAutomationElement,
) -> (Vec<String>, String) {
    let condition = match unsafe { automation.CreateTrueCondition() } {
        Ok(condition) => condition,
        Err(error) => return (Vec::new(), format!("CreateTrueCondition: {error}")),
    };
    let found = match unsafe { frame.FindAll(TreeScope_Descendants, &condition) } {
        Ok(found) => found,
        Err(error) => return (Vec::new(), format!("FindAll: {error}")),
    };
    let length = match unsafe { found.Length() } {
        Ok(length) => length,
        Err(error) => return (Vec::new(), format!("Length: {error}")),
    };
    let mut names = Vec::new();
    for index in 0..length {
        let Ok(element) = (unsafe { found.GetElement(index) }) else {
            continue;
        };
        let Ok(name) = (unsafe { element.CurrentName() }) else {
            continue;
        };
        let text = name.to_string();
        if !text.is_empty() {
            names.push(text);
        }
    }
    (names, String::new())
}

fn read_text(raw_frame: usize, raw_pane: usize) -> Result<Probe> {
    unsafe {
        // The viewer pumps its own loop. This client stays on a fresh MTA thread, matching the prerequisite probe.
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = admit_element(&automation, HWND(raw_frame as *mut _), "frame")?;
        let pane = admit_element(&automation, HWND(raw_pane as *mut _), "pane")?;
        let pane_class = bstr(pane.CurrentClassName(), "class");
        let pane_name = bstr(pane.CurrentName(), "name");
        let (document, pattern_error) = document_text(&pane);
        let (names, names_error) = descendant_names(&automation, &frame);
        Ok(Probe {
            pane_class,
            pane_name,
            document,
            pattern_error,
            names,
            names_error,
        })
    }
}

fn admit_element(
    automation: &IUIAutomation,
    hwnd: HWND,
    label: &str,
) -> Result<IUIAutomationElement> {
    let deadline = Instant::now() + ADMISSION_TIMEOUT;
    loop {
        match unsafe { automation.ElementFromHandle(hwnd) } {
            Ok(element) => return Ok(element),
            Err(error) => {
                if error.code() != windows::core::HRESULT(0x80004005u32 as i32)
                    || Instant::now() >= deadline
                {
                    return Err(windows::core::Error::new(
                        error.code(),
                        format!("{label} admission: {error}"),
                    ));
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

fn query(frame: HWND, pane: HWND) -> Result<Probe> {
    let raw_frame = frame.0 as usize;
    let raw_pane = pane.0 as usize;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(read_text(raw_frame, raw_pane));
    });
    receiver
        .recv_timeout(ADMISSION_TIMEOUT)
        .expect("UIA query did not return within 10s")
}

fn query_pattern<T: Send + 'static>(
    pane: HWND,
    read: impl FnOnce(&IUIAutomationTextPattern) -> Result<T> + Send + 'static,
) -> Result<T> {
    query_native_pattern(pane, UIA_TextPatternId, read)
}

fn query_native_pattern<P: windows::core::Interface + 'static, T: Send + 'static>(
    pane: HWND,
    pattern_id: UIA_PATTERN_ID,
    read: impl FnOnce(&P) -> Result<T> + Send + 'static,
) -> Result<T> {
    let raw_pane = pane.0 as usize;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result = (|| -> Result<T> {
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
                let _apartment = Apartment;
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
                let pane = admit_element(&automation, HWND(raw_pane as *mut _), "pane")?;
                let pattern = pane.GetCurrentPatternAs::<P>(pattern_id).map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("pattern {} admission: {error}", pattern_id.0),
                    )
                })?;
                read(&pattern)
            }
        })();
        sender.send(result).expect("send range probe");
    });
    receiver
        .recv_timeout(ADMISSION_TIMEOUT)
        .expect("range query returns within admission bound")
}

fn query_range<T: Send + 'static>(
    pane: HWND,
    read: impl FnOnce(&IUIAutomationTextRange) -> Result<T> + Send + 'static,
) -> Result<T> {
    query_pattern(pane, move |pattern| unsafe {
        let range = pattern.DocumentRange().map_err(|error| {
            windows::core::Error::new(error.code(), format!("document range: {error}"))
        })?;
        read(&range)
    })
}

fn isolated_client(test: &str) -> bool {
    if let Some(parent) = isolated_owner() {
        println!("native-uia-owned:{}:{parent}", std::process::id());
        return false;
    }
    // UIAutomationCore can double-free remote client state when parallel tests
    // share a process. Keep tests parallel, but give each client its own process.
    let mut command = Command::new(std::env::current_exe().expect("native UIA test executable"));
    command.args([
        test,
        "--exact",
        "--nocapture",
        "--skip",
        &format!("native-uia-owner:{}", std::process::id()),
    ]);
    if let Some(executable) = candidate_executable() {
        command.args([
            "--skip",
            &format!("native-vdiff-exe:{}", executable.display()),
        ]);
    }
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start isolated native UIA client");
    let pid = child.id();
    let run = child
        .wait_with_output()
        .expect("isolated UIA client output");
    check_isolated_output(test, pid, &run).unwrap_or_else(|error| panic!("{error}"));
    if [
        "active_desktop_defers_owned_activation_but_keeps_uia_concurrent",
        "captured_pointer_selection_copies_exact_source_span",
        "captured_selection_is_bound_to_file_and_view",
        "captured_nul_document_range_reaches_final_source_text",
        "captured_nul_get_text_reports_counted_return_in_owned_log",
    ]
    .contains(&test)
    {
        println!("{}", String::from_utf8_lossy(&run.stdout));
    }
    true
}

// Test-only explicit argv, parallel to the isolated-owner protocol. This is
// not application environment configuration or a product viewer flag.
fn candidate_executable() -> Option<std::path::PathBuf> {
    std::env::args().find_map(|arg| {
        arg.strip_prefix("native-vdiff-exe:")
            .map(std::path::PathBuf::from)
    })
}

fn check_isolated_output(
    test: &str,
    pid: u32,
    run: &std::process::Output,
) -> std::result::Result<(), String> {
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    if !run.status.success() {
        return Err(format!(
            "isolated UIA test {test}, client {pid}, exit {:?}:\n{stdout}\n{stderr}",
            run.status.code()
        ));
    }
    let receipt = format!("native-uia-owned:{pid}:{}", std::process::id());
    if !stdout.lines().any(|line| line == receipt)
        || !stdout.contains(&format!("test {test} ... ok"))
        || !stdout.contains("test result: ok. 1 passed; 0 failed")
    {
        return Err(format!(
            "isolated UIA test {test}, client {pid}, missing execution receipt:\n{stdout}\n{stderr}"
        ));
    }
    Ok(())
}

fn isolated_owner() -> Option<u32> {
    std::env::args()
        .find_map(|arg| arg.strip_prefix("native-uia-owner:").map(str::to_owned))
        .map(|value| value.parse().expect("isolated UIA owner PID"))
}

// These coordinates were measured BEFORE product changes by the independent
// session-only selection-geometry-oracle (Consolas 16 normal/en-US,
// HitTestTextPosition 11 and 20). They are fixture metrics, not candidate hits.
// Only DIP -> physical-pixel rounding is allowed (at most half a pixel).
const SELECTION_SPAN: &str = "e\u{0301}\u{1f600}\t\u{3b2}eta";
const SELECTION_BODY: &str = "prefix e\u{0301}\u{1f600}\t\u{3b2}eta suffix";

struct SelectionDpi(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);
impl Drop for SelectionDpi {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn selection_capture(name: &str, long: bool) -> Result<(OwnedViewer, Found)> {
    let fixture = std::env::temp_dir().join(format!("soda-{name}-{}.json", std::process::id()));
    let mut text = format!("{SELECTION_BODY}\n");
    if long {
        text.push_str(
            &(2..=100)
                .map(|n| format!("source row {n}\n"))
                .collect::<String>(),
        );
    }
    std::fs::write(
        &fixture,
        json!({
            "ok": true, "command": "diff", "data": [
                {"kind":"file", "path":"selection-a.txt", "oldContent":text, "newContent":text},
                {"kind":"file", "path":"selection-b.txt", "oldContent":text, "newContent":text}
            ]
        })
        .to_string(),
    )
    .expect("write independent literal selection fixture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove consumed selection fixture");
    result
}

fn selected_text(pane: HWND) -> Result<Vec<String>> {
    query_pattern(pane, |pattern| unsafe {
        let ranges = pattern.GetSelection()?;
        (0..ranges.Length()?)
            .map(|n| Ok(ranges.GetElement(n)?.GetText(-1)?.to_string()))
            .collect()
    })
}

fn selection_points(pane: HWND, right: bool) -> Result<[(i32, i32); 2]> {
    unsafe {
        let mut rect = windows::Win32::Foundation::RECT::default();
        windows::Win32::UI::WindowsAndMessaging::GetClientRect(pane, &mut rect)?;
        let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(pane) as f32 / 96.0;
        assert!(scale > 0.0, "geometry setup: real current DPI");
        let origin = if right { rect.right as f32 / 2.0 } else { 0.0 };
        Ok([96.765625, 163.1875].map(|x| {
            (
                (origin + x * scale).round() as i32,
                (10.0 * scale).round() as i32,
            )
        }))
    }
}

fn mouse_point(pane: HWND, message: u32, point: (i32, i32), down: bool) {
    let packed = (point.0 as u16 as u32) | ((point.1 as u16 as u32) << 16);
    unsafe {
        SendMessageW(
            pane,
            message,
            Some(WPARAM(usize::from(down))),
            Some(LPARAM(packed as isize)),
        );
    }
}

fn paint_pixel(pane: HWND, point: (i32, i32)) -> u32 {
    unsafe {
        // Fence the producer's native queue, not just the consumer/compositor.
        SendMessageW(
            pane,
            windows::Win32::UI::WindowsAndMessaging::WM_NULL,
            None,
            None,
        );
        windows::Win32::Graphics::Gdi::UpdateWindow(pane).expect("paint fixture");
        SendMessageW(
            pane,
            windows::Win32::UI::WindowsAndMessaging::WM_NULL,
            None,
            None,
        );
        // WM_PAINT/EndDraw completion does not fence the compositor-facing
        // surface. Wait for native presentation before reading either baseline
        // or highlight; otherwise a cleared selection can still sample blue.
        windows::Win32::Graphics::Dwm::DwmFlush().expect("native presentation fence");
        let dc = windows::Win32::Graphics::Gdi::GetDC(Some(pane));
        assert!(!dc.0.is_null(), "pixel observation setup");
        let pixel = windows::Win32::Graphics::Gdi::GetPixel(dc, point.0, point.1).0;
        assert_eq!(windows::Win32::Graphics::Gdi::ReleaseDC(Some(pane), dc), 1);
        assert_ne!(pixel, u32::MAX, "pixel observation setup");
        pixel
    }
}

fn selection_rectangles(pane: HWND) -> Result<Vec<f64>> {
    query_pattern(pane, |pattern| unsafe {
        use windows::Win32::System::Ole::*;
        let range = pattern.GetSelection()?.GetElement(0)?;
        let array = range.GetBoundingRectangles()?;
        let lower = SafeArrayGetLBound(array, 1)?;
        let upper = SafeArrayGetUBound(array, 1)?;
        let mut data = std::ptr::null_mut();
        SafeArrayAccessData(array, &mut data)?;
        let values =
            std::slice::from_raw_parts(data.cast::<f64>(), (upper - lower + 1) as usize).to_vec();
        SafeArrayUnaccessData(array)?;
        SafeArrayDestroy(array)?;
        Ok(values)
    })
}

fn pointer_ownership(pane: HWND) -> Result<(bool, bool)> {
    unsafe {
        let thread = GetWindowThreadProcessId(pane, None);
        let mut info = windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO {
            cbSize: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO>()
                as u32,
            ..Default::default()
        };
        windows::Win32::UI::WindowsAndMessaging::GetGUIThreadInfo(thread, &mut info)?;
        Ok((info.hwndFocus == pane, info.hwndCapture == pane))
    }
}

fn invoke_owned_context_menu(
    process: &OwnedViewer,
    found: &Found,
    command: &'static str,
    expected_enabled: bool,
) -> Result<()> {
    process.assert_live(found.frame, "context menu");
    let clipboard_before =
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(found.frame, Some(&mut pid));
        windows::Win32::UI::WindowsAndMessaging::PostMessageW(
            Some(found.pane),
            windows::Win32::UI::WindowsAndMessaging::WM_CONTEXTMENU,
            WPARAM(found.pane.0 as usize),
            LPARAM(-1),
        )?;
    }
    unsafe extern "system" fn menu(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            let search = &mut *(data.0 as *mut (u32, Option<HWND>));
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == search.0 && IsWindowVisible(hwnd).as_bool() && class_name(hwnd) == "#32768" {
                search.1 = Some(hwnd);
            }
            true.into()
        }
    }
    let popup: HWND = until(|| {
        process.assert_live(found.frame, "native popup observation");
        let mut search: (u32, Option<HWND>) = (pid, None);
        unsafe {
            EnumWindows(Some(menu), LPARAM((&mut search as *mut _) as isize)).ok()?;
        }
        search.1
    })
    .unwrap_or_else(|| {
        let thread = unsafe { GetWindowThreadProcessId(found.frame, None) };
        assert_ne!(thread, 0, "never query current-thread GUI state for an exited owned viewer");
        let mut info = windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO {
            cbSize: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let result = unsafe { windows::Win32::UI::WindowsAndMessaging::GetGUIThreadInfo(thread, &mut info) };
        panic!("actual receipt-owned native context menu; thread={thread}; query={result:?}; state={info:?}");
    });
    let raw = popup.0 as usize;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let result: Result<()> = (|| unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let _apartment = Apartment;
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let root = automation.ElementFromHandle(HWND(raw as *mut _))?;
            assert_eq!(
                root.CurrentProcessId()?,
                pid as i32,
                "receipt-owned native popup"
            );
            assert!(
                !root.CurrentIsOffscreen()?.as_bool(),
                "actual visible native popup"
            );
            let condition = automation.CreatePropertyCondition(
                windows::Win32::UI::Accessibility::UIA_NamePropertyId,
                &windows::Win32::System::Variant::VARIANT::from(command),
            )?;
            let item = root.FindFirst(TreeScope_Descendants, &condition)?;
            assert_eq!(
                item.CurrentIsEnabled()?.as_bool(),
                expected_enabled,
                "actual native command enabled state"
            );
            item
                .GetCurrentPatternAs::<windows::Win32::UI::Accessibility::IUIAutomationInvokePattern>(
                    windows::Win32::UI::Accessibility::UIA_InvokePatternId,
                )?
                .Invoke()?;
            Ok(())
        })();
        sender.send(result).expect("send owned menu probe");
    });
    let invocation = receiver
        .recv_timeout(ADMISSION_TIMEOUT)
        .expect("owned native menu invocation within admission bound");
    if invocation.is_err() {
        // A disabled native command remains a real visible menu. Cancel its
        // modal loop via the owner's public message, then prove the viewer
        // remains usable rather than converting an invocation error to PASS.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(found.frame),
                windows::Win32::UI::WindowsAndMessaging::WM_CANCELMODE,
                WPARAM(0),
                LPARAM(0),
            )?;
        }
    }
    // Invoke on a native menu may return before its modal loop and WM_COPY
    // dispatch finish. The next pointer gesture must not enter that menu loop.
    println!("native-menu-after-invoke: popup_live={}", unsafe {
        windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(popup)).as_bool()
    });
    until(|| {
        process.assert_live(found.frame, "native menu completion");
        unsafe {
            let thread = GetWindowThreadProcessId(found.frame, None);
            let mut info = windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO {
                cbSize: std::mem::size_of::<windows::Win32::UI::WindowsAndMessaging::GUITHREADINFO>(
                ) as u32,
                ..Default::default()
            };
            windows::Win32::UI::WindowsAndMessaging::GetGUIThreadInfo(thread, &mut info).ok()?;
            (!windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(popup)).as_bool()
                && info.hwndMenuOwner.is_invalid())
            .then_some(())
        }
    })
    .expect("owned popup destroyed and native menu loop ended");
    unsafe {
        SendMessageW(
            found.frame,
            windows::Win32::UI::WindowsAndMessaging::WM_NULL,
            None,
            None,
        );
    }
    if command == "Copy" && invocation.is_ok() {
        #[link(name = "user32")]
        unsafe extern "system" {
            #[link_name = "GetOpenClipboardWindow"]
            fn open_clipboard_window() -> HWND;
        }
        // Popup destruction precedes command dispatch. Observe the clipboard
        // commit itself before reading it, rather than trusting a reentrant
        // WM_NULL handled while TrackPopupMenu is still returning.
        until(|| {
            process.assert_live(found.frame, "native Copy completion");
            unsafe {
                (windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
                    != clipboard_before
                    // NULL means no window holds the clipboard. The generated
                    // Result wrapper incorrectly treats that normal state as
                    // an error and can carry an unrelated stale LastError.
                    && open_clipboard_window().is_invalid())
                .then_some(())
            }
        })
        .expect("native Copy commits its clipboard update");
    }
    invocation
}

fn unicode_clipboard(pane: HWND) -> Result<Option<String>> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        OpenClipboard(Some(pane)).map_err(|error| {
            windows::core::Error::new(
                error.code(),
                format!("selection test clipboard read: OpenClipboard failed: {error}"),
            )
        })?;
        let result = (|| {
            if IsClipboardFormatAvailable(13).is_err() {
                return Ok(None);
            }
            let handle = GetClipboardData(13)?;
            let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
            let count = GlobalSize(memory) / 2;
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let units = std::slice::from_raw_parts(pointer, count);
            let end = units.iter().position(|u| *u == 0).unwrap_or(count);
            let text = String::from_utf16_lossy(&units[..end]);
            // GlobalUnlock returning false with NO_ERROR means lock count became zero.
            windows::Win32::Foundation::SetLastError(windows::Win32::Foundation::WIN32_ERROR(0));
            let unlock = GlobalUnlock(memory);
            if let Err(error) = unlock {
                if windows::Win32::Foundation::GetLastError().0 != 0 {
                    return Err(error);
                }
            }
            Ok(Some(text))
        })();
        let close = CloseClipboard().map_err(|error| {
            windows::core::Error::new(
                error.code(),
                format!("selection test clipboard read: CloseClipboard failed: {error}"),
            )
        });
        result.and_then(|value| close.map(|()| value))
    }
}

fn clear_owned_test_clipboard(pane: HWND, sequence: u32) -> Result<()> {
    use windows::Win32::System::DataExchange::*;
    unsafe {
        // The product's real Ctrl+C deliberately replaces the clipboard. Remove
        // only this test's last owned value, never another app's later change.
        if GetClipboardSequenceNumber() != sequence || GetClipboardOwner()? != pane {
            return Ok(());
        }
        OpenClipboard(Some(pane)).map_err(|error| {
            let opener = GetOpenClipboardWindow().unwrap_or_default();
            let mut opener_pid = 0;
            let mut viewer_pid = 0;
            GetWindowThreadProcessId(opener, Some(&mut opener_pid));
            GetWindowThreadProcessId(pane, Some(&mut viewer_pid));
            windows::core::Error::new(
                error.code(),
                format!("selection test clipboard cleanup: OpenClipboard failed: {error}; opener HWND={:?}, PID={opener_pid}, class={}; viewer PID={viewer_pid}; client PID={}",
                    opener.0, class_name(opener), std::process::id()),
            )
        })?;
        let clear = (|| {
            if GetClipboardSequenceNumber() == sequence && GetClipboardOwner()? == pane {
                EmptyClipboard().map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("selection test clipboard cleanup: EmptyClipboard failed: {error}"),
                    )
                })
            } else {
                Ok(())
            }
        })();
        let close = CloseClipboard();
        clear.and(close)
    }
}

#[test]
fn captured_pointer_selection_copies_exact_source_span() -> Result<()> {
    if isolated_client("captured_pointer_selection_copies_exact_source_span") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null(), "physical pointer geometry setup");
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("pointer-selection", false)?;
    let mut observations = Vec::new();
    let mut clipboard_sequence = None;
    for column in 0..3 {
        if column == 1 {
            unsafe {
                SendMessageW(found.frame, WM_COMMAND, Some(WPARAM(SPLIT_COMMAND)), None);
            }
        }
        let points = selection_points(found.pane, column == 2)?;
        // Background sample at the native rectangle's top, below its 2.546875 DIP top.
        let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(found.pane) } as f32 / 96.0;
        let pixel_point = (
            points[0].0 + (2.0 * scale).round() as i32,
            (4.0 * scale).round() as i32,
        );
        for reverse in [false, true] {
            let [start, end] = if reverse {
                [points[1], points[0]]
            } else {
                points
            };
            mouse_point(
                found.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
                start,
                true,
            );
            let captured = pointer_ownership(found.pane)? == (true, true);
            // Observe the cleared background AFTER button-down and BEFORE movement,
            // not a best-effort UIA degenerate Select which the client may reject.
            let before = paint_pixel(found.pane, pixel_point);
            mouse_point(
                found.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
                end,
                true,
            );
            mouse_point(
                found.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
                end,
                false,
            );
            let released = !pointer_ownership(found.pane)?.1;
            let selection = selected_text(found.pane).map_err(|e| e.to_string());
            println!(
                "native-selection-query: column={column}; reverse={reverse}; selection={selection:?}"
            );
            let highlighted =
                paint_pixel(found.pane, pixel_point) != before && captured && released;
            // WM_CHAR ETX is the public character message generated by translating
            // Ctrl+C, and avoids changing another concurrent client's global key state.
            unsafe {
                SendMessageW(
                    found.pane,
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
                    Some(WPARAM(0x43)),
                    None,
                );
                SendMessageW(
                    found.pane,
                    windows::Win32::UI::WindowsAndMessaging::WM_CHAR,
                    Some(WPARAM(3)),
                    None,
                );
            }
            let copied = unicode_clipboard(found.pane)
                .map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("selection clipboard read at column {column}, reverse {reverse}: {error}"),
                    )
                })?
                .unwrap_or_default();
            if copied == SELECTION_SPAN {
                clipboard_sequence = Some(unsafe {
                    windows::Win32::System::DataExchange::GetClipboardSequenceNumber()
                });
            }
            // Do not print unrelated clipboard contents on RED.
            observations.push((
                selection == Ok(vec![SELECTION_SPAN.to_owned()]),
                highlighted,
                copied == SELECTION_SPAN,
            ));
        }
        if let Some(sequence) = clipboard_sequence {
            clear_owned_test_clipboard(found.pane, sequence).map_err(|error| {
                windows::core::Error::new(
                    error.code(),
                    format!("selection clipboard cleanup at column {column}: {error}"),
                )
            })?;
        }
    }
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let passed = observations
        .iter()
        .flat_map(|(a, b, c)| [*a, *b, *c])
        .filter(|v| *v)
        .count();
    println!("native-selection-required: passed={passed}; total=18; observations={observations:?}");
    assert_eq!(
        observations,
        vec![(true, true, true); 6],
        "exact source selection, visible highlight and Ctrl+C for forward/reverse unified/old/new"
    );
    // Continue in this single clipboard-owning case; other isolated UIA cases
    // remain concurrent and never compete for CF_UNICODETEXT.
    let fixture = std::env::temp_dir().join(format!("soda-whole-copy-{}.json", std::process::id()));
    const OLD_SOURCE: &str = "old e\u{0301}😀\tβeta\r\n\r\nold final\r\n";
    const NEW_SOURCE: &str = "new e\u{0301}😀\tβeta\r\n\r\nnew final\r\n";
    std::fs::write(
        &fixture,
        json!({"ok":true,"command":"diff","data":[
            {"kind":"file","path":"whole.txt","oldContent":OLD_SOURCE,"newContent":NEW_SOURCE}
        ]})
        .to_string(),
    )
    .expect("independent exact CRLF/empty-line copy fixture");
    let (whole_process, whole) = launch_capture(&fixture)?;
    std::fs::remove_file(&fixture).expect("remove consumed whole-source fixture");
    let disabled = invoke_owned_context_menu(&whole_process, &whole, "Copy", false)
        .expect_err("real native Copy is disabled without a source selection");
    assert_eq!(
        disabled.code().0 as u32,
        windows::Win32::UI::Accessibility::UIA_E_INVALIDOPERATION,
        "the actual Windows native menu provider reports InvalidOperation for this disabled item"
    );
    whole_process.assert_live(whole.frame, "disabled menu command recovery");
    assert!(
        selected_text(whole.pane)?.is_empty(),
        "cancelled disabled Copy preserves no selection"
    );
    let mut whole_observations = Vec::new();
    let mut context_observations = Vec::new();
    let mut context_select_all = Vec::new();
    for (split, expected) in [(false, NEW_SOURCE), (true, OLD_SOURCE)] {
        unsafe {
            if split {
                SendMessageW(whole.frame, WM_COMMAND, Some(WPARAM(SPLIT_COMMAND)), None);
                // Explicitly activate the old column through the real pointer path.
                mouse_point(
                    whole.pane,
                    windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
                    (4, 4),
                    true,
                );
                mouse_point(
                    whole.pane,
                    windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
                    (4, 4),
                    false,
                );
            }
            SendMessageW(
                whole.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_CHAR,
                Some(WPARAM(1)),
                None,
            );
            SendMessageW(
                whole.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_COPY,
                None,
                None,
            );
        }
        let copied = unicode_clipboard(whole.pane)?.unwrap_or_default();
        let exact = copied == expected;
        whole_observations.push(exact);
        if exact {
            let sequence =
                unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            clear_owned_test_clipboard(whole.pane, sequence)?;
        }
        // Positive recovery after disabled invocation/cancellation: a fresh
        // real popup selects the entire active source and exact copy works.
        invoke_owned_context_menu(&whole_process, &whole, "Select all", true)?;
        unsafe {
            SendMessageW(
                whole.pane,
                windows::Win32::UI::WindowsAndMessaging::WM_COPY,
                None,
                None,
            );
        }
        let exact = unicode_clipboard(whole.pane)?.unwrap_or_default() == expected;
        context_select_all.push(exact);
        if exact {
            let sequence =
                unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            clear_owned_test_clipboard(whole.pane, sequence)?;
        }
        // Additional real context-menu proof; retain the original WM_COPY
        // pathway and exact whole-source assertions above unchanged.
        invoke_owned_context_menu(&whole_process, &whole, "Copy", true)?;
        let exact = unicode_clipboard(whole.pane)?.unwrap_or_default() == expected;
        context_observations.push(exact);
        if exact {
            let sequence =
                unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            clear_owned_test_clipboard(whole.pane, sequence)?;
        }
    }
    unsafe {
        PostMessageW(Some(whole.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(whole_process.0, 10_000), WAIT_OBJECT_0);
    }
    println!("native-whole-source-required: observations={whole_observations:?}");
    assert_eq!(
        whole_observations,
        vec![true, true],
        "Select All copies exact active source, including blank lines and final CRLF, without synthetic labels"
    );
    assert_eq!(
        context_observations,
        vec![true, true],
        "real native context menu copies each exact active source"
    );
    assert_eq!(context_select_all, vec![true, true], "real menu Select all recovers after disabled Copy cancellation and copies exact old/new source");
    Ok(())
}

#[test]
fn captured_owned_caption_handoff_uses_receipt_geometry() -> Result<()> {
    if isolated_client("captured_owned_caption_handoff_uses_receipt_geometry") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let (first_process, first) = launch()?;
    let (second_process, second) = launch()?;
    assert_eq!(
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() },
        second.frame
    );
    activate_owned_caption(&first_process, &first)?;
    assert_eq!(
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() },
        first.frame
    );
    let text = query(first.frame, first.pane)?.document;
    assert!(
        VISIBLE_LABELS.iter().all(|label| text.contains(label)),
        "normal owned caption activation preserves actual source"
    );
    unsafe {
        desktop_close_message(Some(first.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(first_process.0, 10_000), WAIT_OBJECT_0);
        desktop_close_message(Some(second.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(second_process.0, 10_000), WAIT_OBJECT_0);
    }
    Ok(())
}

#[test]
fn active_desktop_defers_owned_activation_but_keeps_uia_concurrent() -> Result<()> {
    use std::io::{BufRead, Read, Write};
    const TEST: &str = "active_desktop_defers_owned_activation_but_keeps_uia_concurrent";
    if let Some(address) =
        std::env::args().find_map(|arg| arg.strip_prefix("native-desktop-peer:").map(str::to_owned))
    {
        assert!(
            !isolated_client(TEST),
            "peer is an exactly routed isolated client"
        );
        let (frame, pane) = address.split_once(':').expect("owned peer probe addresses");
        let probe = read_text(
            frame.parse().expect("owned frame address"),
            pane.parse().expect("owned pane address"),
        )?;
        assert!(
            probe.document.contains(SELECTION_BODY),
            "remote UIA succeeds during another client's gesture"
        );
        println!("native-desktop-peer-uia:{}", std::process::id());
        std::io::stdout()
            .flush()
            .expect("publish concurrent UIA receipt");
        let _desktop = ActiveDesktop::reserve()?;
        println!("native-desktop-peer-acquired:{}", std::process::id());
        let (process, found) = launch()?;
        println!("native-desktop-peer-activated:{}", std::process::id());
        unsafe {
            desktop_close_message(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
            assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
        }
        return Ok(());
    }
    if isolated_client(TEST) {
        return Ok(());
    }
    let desktop = ActiveDesktop::reserve()?;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null());
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("desktop-positive-guard", false)?;
    let points = selection_points(found.pane, false)?;
    let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(found.pane) } as f32 / 96.0;
    let sample = (
        points[0].0 + (2.0 * scale).round() as i32,
        (4.0 * scale).round() as i32,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
        points[0],
        true,
    );
    assert_eq!(
        pointer_ownership(found.pane)?,
        (true, true),
        "owned drag before contender starts"
    );
    assert!(
        query(found.frame, found.pane)?
            .document
            .contains(SELECTION_BODY),
        "initial retained drag exposes the exact source document"
    );
    let before = paint_pixel(found.pane, sample);
    let mut command = Command::new(std::env::current_exe().expect("test executable"));
    command.args([
        TEST,
        "--exact",
        "--nocapture",
        "--skip",
        &format!("native-uia-owner:{}", std::process::id()),
        "--skip",
        &format!(
            "native-desktop-peer:{}:{}",
            found.frame.0 as usize, found.pane.0 as usize
        ),
    ]);
    if let Some(executable) = candidate_executable() {
        command.args([
            "--skip",
            &format!("native-vdiff-exe:{}", executable.display()),
        ]);
    }
    let mut peer = OwnedClient(
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("owned independent contender"),
    );
    let peer_pid = peer.0.id();
    let output = peer.0.stdout.take().expect("peer stdout");
    let errors = peer.0.stderr.take().expect("peer stderr");
    let (sender, receiver) = mpsc::channel();
    let stdout = thread::spawn(move || {
        let mut reader = std::io::BufReader::new(output);
        let mut bytes = Vec::new();
        loop {
            let mut line = Vec::new();
            if reader
                .read_until(b'\n', &mut line)
                .expect("peer stdout read")
                == 0
            {
                break;
            }
            let _ = sender.send(String::from_utf8_lossy(&line).trim_end().to_owned());
            bytes.extend(line);
        }
        bytes
    });
    let stderr = thread::spawn(move || {
        let mut errors = errors;
        let mut bytes = Vec::new();
        errors.read_to_end(&mut bytes).expect("peer stderr read");
        bytes
    });
    let mut concurrent_uia = false;
    loop {
        let line = receiver
            .recv_timeout(ADMISSION_TIMEOUT)
            .expect("peer handshake within admission bound");
        if line == format!("native-desktop-peer-uia:{peer_pid}") {
            concurrent_uia = true;
        }
        assert!(
            !line.starts_with("native-desktop-peer-acquired:"),
            "contender activated before gesture ended"
        );
        if line.starts_with(&format!("native-desktop-waiting:{peer_pid}:")) {
            assert!(
                concurrent_uia,
                "real independent UIA query preceded resource wait"
            );
            break;
        }
    }
    assert_eq!(
        pointer_ownership(found.pane)?,
        (true, true),
        "contender waits without cancelling owned gesture"
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
        points[1],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
        points[1],
        false,
    );
    assert_eq!(selected_text(found.pane)?, vec![SELECTION_SPAN.to_owned()]);
    assert_ne!(
        paint_pixel(found.pane, sample),
        before,
        "real gesture highlight survives concurrent UIA"
    );
    assert!(
        !pointer_ownership(found.pane)?.1,
        "completed gesture releases native capture"
    );
    println!("native-desktop-gesture-complete:{}", std::process::id());
    drop(desktop);
    // Never wait for a contender/isolated client's final exit while owning the resource.
    let status = peer.0.wait().expect("owned contender final exit");
    let run = std::process::Output {
        status,
        stdout: stdout.join().expect("peer stdout reader"),
        stderr: stderr.join().expect("peer stderr reader"),
    };
    check_isolated_output(TEST, peer_pid, &run).unwrap_or_else(|error| panic!("{error}"));
    let text = String::from_utf8_lossy(&run.stdout);
    assert!(text.contains(&format!("native-desktop-peer-acquired:{peer_pid}")));
    assert!(text.contains(&format!("native-desktop-peer-activated:{peer_pid}")));
    println!("{text}");
    unsafe {
        desktop_close_message(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    Ok(())
}

#[test]
fn captured_source_details_dialog_is_owned_and_keeps_the_view_alive() -> Result<()> {
    if isolated_client("captured_source_details_dialog_is_owned_and_keeps_the_view_alive") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (process, found) = launch()?;
    unsafe extern "system" fn dialog(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            let pair = &mut *(data.0 as *mut (HWND, Option<HWND>));
            if class_name(hwnd) == "#32770"
                && IsWindowVisible(hwnd).as_bool()
                && GetWindow(hwnd, GW_OWNER).ok() == Some(pair.0)
            {
                pair.1 = Some(hwnd);
            }
        }
        true.into()
    }
    unsafe {
        PostMessageW(Some(found.frame), WM_COMMAND, WPARAM(6), LPARAM(0))?;
    }
    let popup: Option<HWND> = until(|| {
        let mut pair: (HWND, Option<HWND>) = (found.frame, None);
        unsafe {
            EnumWindows(
                Some(dialog),
                LPARAM((&mut pair as *mut (HWND, Option<HWND>)) as isize),
            )
            .expect("enumerate owned modal dialog");
        }
        pair.1
    });
    let mut dialog_ok = false;
    if let Some(popup) = popup {
        let raw = popup.0 as usize;
        let names = query_pattern(found.pane, move |_| unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            let root = automation.ElementFromHandle(HWND(raw as *mut _))?;
            let names = descendant_names(&automation, &root);
            let ok = automation.CreatePropertyCondition(
                windows::Win32::UI::Accessibility::UIA_NamePropertyId,
                &windows::Win32::System::Variant::VARIANT::from("OK"),
            )?;
            root.FindFirst(TreeScope_Descendants, &ok)?
                .GetCurrentPatternAs::<windows::Win32::UI::Accessibility::IUIAutomationInvokePattern>(
                    windows::Win32::UI::Accessibility::UIA_InvokePatternId)?.Invoke()?;
            Ok(names)
        })?;
        println!("native-source-dialog-names: {names:?}");
        dialog_ok = names.1.is_empty()
            && names.0.iter().any(|name| {
                name.contains("a.txt")
                    && name.contains("Read-only captured input")
                    && name.contains("Old source: 14 UTF-8 bytes")
                    && name.contains("New source: 14 UTF-8 bytes")
            });
    }
    let after = query_pattern(found.pane, |pattern| unsafe {
        Ok(pattern.DocumentRange()?.GetText(-1)?.to_string())
    })?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert!(
        dialog_ok && after == VISIBLE_LABELS.join("\n"),
        "owned native source-details dialog exposes truthful source metadata and returns to the unchanged pane"
    );
    Ok(())
}

#[test]
fn captured_source_rectangles_clip_and_navigate_the_real_viewport() -> Result<()> {
    if isolated_client("captured_source_rectangles_clip_and_navigate_the_real_viewport") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null());
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("source-geometry", true)?;
    let points = selection_points(found.pane, false)?;
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
        points[0],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
        points[1],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
        points[1],
        false,
    );
    let mut client = windows::Win32::Foundation::RECT::default();
    let mut origin = windows::Win32::Foundation::POINT::default();
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::GetClientRect(found.pane, &mut client)?;
        windows::Win32::Graphics::Gdi::ClientToScreen(found.pane, &mut origin).ok()?;
    }
    let bounds = [
        origin.x as f64,
        origin.y as f64,
        (origin.x + client.right) as f64,
        (origin.y + client.bottom) as f64,
    ];
    let raw_pane = found.pane.0 as usize;
    let checks = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::System::Ole::{
            SafeArrayDestroy, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
        };
        // UIA's client proxy virtualizes geometry to this MTA thread's DPI
        // context. Match the physical Win32 oracle, as in the lifecycle case.
        let previous = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        assert!(!previous.0.is_null(), "physical UIA clipping probe setup");
        let _dpi = SelectionDpi(previous);
        let rectangles = |range: &IUIAutomationTextRange| -> Result<Vec<f64>> {
            let array = range.GetBoundingRectangles()?;
            let result = (|| {
                let lower = SafeArrayGetLBound(array, 1)?;
                let upper = SafeArrayGetUBound(array, 1)?;
                let mut values = Vec::new();
                for index in lower..=upper {
                    let mut value = 0_f64;
                    SafeArrayGetElement(array, &index, (&mut value as *mut f64).cast())?;
                    values.push(value);
                }
                Ok(values)
            })();
            let destroyed = SafeArrayDestroy(array);
            result.and_then(|value| destroyed.map(|()| value))
        };
        let inside = |values: &[f64]| {
            !values.is_empty()
                && values.len().is_multiple_of(4)
                && values.chunks_exact(4).all(|r| {
                    r.iter().all(|v| v.is_finite())
                        && r[2] > 0.0
                        && r[3] > 0.0
                        && r[0] >= bounds[0]
                        && r[1] >= bounds[1]
                        && r[0] + r[2] <= bounds[2]
                        && r[1] + r[3] <= bounds[3]
                })
        };
        let source = pattern.GetSelection()?.GetElement(0)?;
        let initial = rectangles(&source)?;
        let full = pattern.DocumentRange()?;
        let at_top = rectangles(&full)?;
        SendMessageW(
            HWND(raw_pane as *mut _),
            WM_VSCROLL,
            Some(WPARAM(SB_BOTTOM.0 as usize)),
            None,
        );
        let offscreen = rectangles(&source)?;
        let at_bottom = rectangles(&full)?;
        println!("native-geometry-observed: pane={bounds:?}; selected={initial:?}; top-first={:?}; bottom-first={:?}",
            at_top.get(..4), at_bottom.get(..4));
        let unchanged = source.GetText(-1)? == SELECTION_SPAN;
        source.ScrollIntoView(true)?;
        let restored = rectangles(&source)?;
        Ok((
            inside(&initial),
            inside(&at_top),
            offscreen.is_empty(),
            inside(&at_bottom),
            at_bottom != at_top,
            unchanged,
            restored == initial,
            pattern.GetSelection()?.GetElement(0)?.GetText(-1)? == SELECTION_SPAN,
        ))
    })?;
    unsafe {
        desktop_close_message(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(checks, (true, true, true, true, true, true, true, true),
        "actual physical source rectangles clip to the pane, disappear offscreen, and return through native ScrollIntoView without changing source/selection");
    Ok(())
}

#[test]
fn captured_native_control_fonts_follow_dpi() -> Result<()> {
    if isolated_client("captured_native_control_fonts_follow_dpi") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{GetObjectW, HGDIOBJ, LOGFONTW};
    use windows::Win32::UI::WindowsAndMessaging::*;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null());
    let _dpi = SelectionDpi(previous);
    let (process, found) = launch()?;
    let mut expected = NONCLIENTMETRICSW {
        cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    unsafe {
        windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS.0,
            expected.cbSize,
            Some((&mut expected as *mut NONCLIENTMETRICSW).cast()),
            0,
            192,
        )?;
    }
    let mut frame = RECT::default();
    unsafe {
        GetWindowRect(found.frame, &mut frame)?;
        SendMessageW(
            found.frame,
            WM_DPICHANGED,
            Some(WPARAM(192 | (192 << 16))),
            Some(LPARAM((&frame as *const RECT) as isize)),
        );
    }
    let mut observations = Vec::new();
    for class in [
        windows::core::w!("SysTreeView32"),
        windows::core::w!("ToolbarWindow32"),
    ] {
        let control = unsafe { FindWindowExW(Some(found.frame), None, class, None)? };
        let handle = unsafe { SendMessageW(control, WM_GETFONT, None, None).0 };
        let mut actual = LOGFONTW::default();
        let copied = unsafe {
            GetObjectW(
                HGDIOBJ(handle as *mut _),
                std::mem::size_of::<LOGFONTW>() as i32,
                Some((&mut actual as *mut LOGFONTW).cast()),
            )
        };
        observations.push(
            copied == std::mem::size_of::<LOGFONTW>() as i32
                && actual.lfHeight == expected.lfMessageFont.lfHeight
                && actual.lfFaceName == expected.lfMessageFont.lfFaceName,
        );
    }
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    println!("native-control-font-required: {observations:?}");
    assert_eq!(
        observations,
        vec![true, true],
        "native tree/toolbar use the system DPI-specific message font, not the fixed default font"
    );
    Ok(())
}

#[test]
fn captured_toolbar_navigates_files_and_changes_real_view() -> Result<()> {
    if isolated_client("captured_toolbar_navigates_files_and_changes_real_view") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let fixture =
        std::env::temp_dir().join(format!("soda-toolbar-view-{}.json", std::process::id()));
    std::fs::write(&fixture, json!({"ok":true,"command":"diff","data":[
        {"kind":"file","path":"first.txt","oldContent":"first\n","newContent":"FIRST\n"},
        {"kind":"file","path":"second.txt","oldContent":"shared\nsecond\n","newContent":"shared\nSECOND\n"}
    ]}).to_string()).expect("independent two-file captured fixture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove consumed toolbar fixture");
    let (process, found) = result?;
    let frame = found.frame.0 as usize;
    let observation = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::System::Variant::VARIANT;
        use windows::Win32::UI::Accessibility::*;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = automation.ElementFromHandle(HWND(frame as *mut _))?;
        let invoke = |name: &str| -> Result<()> {
            let condition =
                automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?;
            let button = frame
                .FindFirst(TreeScope_Descendants, &condition)
                .map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("required native toolbar button {name}: {error}"),
                    )
                })?;
            button
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke()
                .map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("invoke toolbar {name}: {error}"),
                    )
                })
        };
        // Capture the public selection before replacing the file/view.
        let old = pattern.DocumentRange()?;
        invoke("Next file")?;
        let pane_condition = automation.CreatePropertyCondition(
            UIA_ClassNamePropertyId,
            &VARIANT::from("SodaNativeDiffPane"),
        )?;
        let pane = frame.FindFirst(TreeScope_Descendants, &pane_condition)?;
        let current = pane
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            .map_err(|error| {
                windows::core::Error::new(error.code(), format!("get second text pattern: {error}"))
            })?;
        let second = current.DocumentRange()?.GetText(-1)?.to_string();
        let stale = old
            .GetText(-1)
            .expect_err("retired first-file range")
            .code()
            .0 as u32
            == UIA_E_ELEMENTNOTAVAILABLE;
        invoke("Split / Unified")?;
        let pane = frame.FindFirst(TreeScope_Descendants, &pane_condition)?;
        let split = pane
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?
            .DocumentRange()?
            .GetText(-1)?
            .to_string();
        invoke("Previous file")?;
        let pane = frame.FindFirst(TreeScope_Descendants, &pane_condition)?;
        let first = pane
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?
            .DocumentRange()?
            .GetText(-1)?
            .to_string();
        Ok((second, stale, split, first))
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        observation?,
        (
            "1   shared\n2 - second\n2 + SECOND".to_owned(),
            true,
            "1   shared\n1   shared\n2 - second\n2 + SECOND".to_owned(),
            "1 - first\n1 + FIRST".to_owned()
        ),
        "real toolbar Invoke changes file/view and invalidates prior source ranges"
    );
    Ok(())
}

#[test]
fn captured_toolbar_reports_command_availability() -> Result<()> {
    if isolated_client("captured_toolbar_reports_command_availability") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let fixture =
        std::env::temp_dir().join(format!("soda-toolbar-avail-{}.json", std::process::id()));
    std::fs::write(
        &fixture,
        json!({"ok":true,"command":"diff","data":[
            {"kind":"file","path":"first.txt","oldContent":"first\n","newContent":"FIRST\n"},
            {"kind":"file","path":"second.txt","oldContent":"second\n","newContent":"SECOND\n"}
        ]})
        .to_string(),
    )
    .expect("independent two-file availability fixture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove availability fixture");
    let (process, found) = result?;
    let frame = found.frame.0 as usize;
    let observation = query_pattern(found.pane, move |_| unsafe {
        use windows::Win32::System::Variant::VARIANT;
        use windows::Win32::UI::Accessibility::*;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = automation.ElementFromHandle(HWND(frame as *mut _))?;
        let enabled = |name: &str| -> Result<bool> {
            let condition =
                automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?;
            let button = frame
                .FindFirst(TreeScope_Descendants, &condition)
                .map_err(|error| {
                    windows::core::Error::new(
                        error.code(),
                        format!("required native toolbar button {name}: {error}"),
                    )
                })?;
            Ok(button.CurrentIsEnabled()?.as_bool())
        };
        let first = [
            enabled("Previous file")?,
            enabled("Next file")?,
            enabled("Copy")?,
            enabled("Select All")?,
            enabled("Source details")?,
            enabled("Split / Unified")?,
        ];
        let invoke = frame.FindFirst(
            TreeScope_Descendants,
            &automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("Next file"))?,
        )?;
        invoke
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
            .Invoke()?;
        let second = [
            enabled("Previous file")?,
            enabled("Next file")?,
            enabled("Copy")?,
            enabled("Select All")?,
            enabled("Source details")?,
            enabled("Split / Unified")?,
        ];
        Ok((first, second))
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        observation?,
        (
            [false, true, false, true, true, true],
            [true, false, false, true, true, true]
        ),
        "toolbar availability follows file edges and requires a selection for Copy"
    );
    Ok(())
}

#[test]
fn captured_binary_is_visible_without_fabricating_empty_text() -> Result<()> {
    if isolated_client("captured_binary_is_visible_without_fabricating_empty_text") {
        return Ok(());
    }
    let fixture =
        std::env::temp_dir().join(format!("soda-binary-view-{}.json", std::process::id()));
    std::fs::write(
        &fixture,
        json!({"ok":true,"command":"diff","data":[
            {"kind":"file","path":"binary.bin",
             "orig":{"kind":"inline","encoding":"base64","content":"AA=="},
             "changed":{"kind":"inline","encoding":"base64","content":"AQ=="}}
        ]})
        .to_string(),
    )
    .expect("literal captured binary input");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove consumed binary capture");
    let (process, found) = result?;
    let text = query_pattern(found.pane, |pattern| unsafe {
        Ok(pattern.DocumentRange()?.GetText(-1)?.to_string())
    })?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        text,
        "Binary content — binary.bin\nCaptured input is read-only. Source text is unavailable.",
        "binary captured data has an explicit native presentation, not empty text or startup failure"
    );
    Ok(())
}

#[test]
fn captured_sidebar_drag_preserves_source_selection_and_scales_chrome() -> Result<()> {
    if isolated_client("captured_sidebar_drag_preserves_source_selection_and_scales_chrome") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null());
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("sidebar-drag", true)?;
    let points = selection_points(found.pane, false)?;
    mouse_point(found.pane, WM_LBUTTONDOWN, points[0], true);
    mouse_point(found.pane, WM_MOUSEMOVE, points[1], true);
    mouse_point(found.pane, WM_LBUTTONUP, points[1], false);
    let rect = |hwnd| -> Result<RECT> {
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut rect)?;
        }
        Ok(rect)
    };
    let before = rect(found.pane)?;
    let mut origin = POINT {
        x: before.left,
        y: before.top,
    };
    unsafe {
        ScreenToClient(found.frame, &mut origin).ok()?;
    }
    // Native reference measured a six-DIP separator. Drag through that actual
    // frame-owned strip, not a provider helper or a direct layout command.
    let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(found.frame) } as f32 / 96.0;
    let from = (origin.x - (3.0 * scale).round() as i32, origin.y + 20);
    let to = (from.0 + 80, from.1);
    mouse_point(found.frame, WM_LBUTTONDOWN, from, true);
    mouse_point(found.frame, WM_MOUSEMOVE, to, true);
    mouse_point(found.frame, WM_LBUTTONUP, to, false);
    let dragged = rect(found.pane)?;
    let selection = selected_text(found.pane)?;
    let drag_ok = dragged.left == before.left + 80
        && dragged.right == before.right
        && selection == vec![SELECTION_SPAN.to_owned()];
    let toolbar = unsafe {
        FindWindowExW(
            Some(found.frame),
            None,
            windows::core::w!("ToolbarWindow32"),
            None,
        )?
    };
    let toolbar_before = rect(toolbar)?;
    let frame = rect(found.frame)?;
    let suggested = RECT {
        right: frame.right + 100,
        bottom: frame.bottom + 100,
        ..frame
    };
    unsafe {
        SendMessageW(
            found.frame,
            WM_DPICHANGED,
            Some(WPARAM(192 | (192 << 16))),
            Some(LPARAM((&suggested as *const RECT) as isize)),
        );
    }
    let scaled = rect(toolbar)?;
    println!(
        "native-toolbar-geometry: before={toolbar_before:?}; after={scaled:?}; original_scale={scale}"
    );
    let dpi_ok = scaled.bottom - scaled.top == 54
        && toolbar_before.bottom - toolbar_before.top == (27.0 * scale).round() as i32
        && selected_text(found.pane)? == vec![SELECTION_SPAN.to_owned()];
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    println!("native-layout-required: drag={drag_ok}; dpi={dpi_ok}");
    assert_eq!(
        (drag_ok, dpi_ok),
        (true, true),
        "sidebar drag changes actual pane geometry without losing selection; DPI scales native chrome"
    );
    Ok(())
}

#[test]
fn captured_selection_is_bound_to_file_and_view() -> Result<()> {
    if isolated_client("captured_selection_is_bound_to_file_and_view") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null(), "physical lifecycle geometry setup");
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("selection-lifecycle", true)?;
    let points = selection_points(found.pane, false)?;
    let scale = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(found.pane) } as f32 / 96.0;
    let sample = (
        points[0].0 + (2.0 * scale).round() as i32,
        (4.0 * scale).round() as i32,
    );
    let unselected = paint_pixel(found.pane, sample);
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
        points[0],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
        points[1],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
        points[1],
        false,
    );
    let initial = selected_text(found.pane)?;
    let painted = paint_pixel(found.pane, sample);
    let initial_rectangles = selection_rectangles(found.pane)?;
    assert!(
        !initial_rectangles.is_empty(),
        "selected source has positive physical geometry"
    );
    unsafe {
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(
                windows::Win32::UI::WindowsAndMessaging::SB_LINEDOWN.0 as usize,
            )),
            None,
        );
    }
    let scrolled = selected_text(found.pane)?;
    unsafe {
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(
                windows::Win32::UI::WindowsAndMessaging::SB_TOP.0 as usize,
            )),
            None,
        );
    }
    // A source-geometry request is completed on the producer STA after its
    // pending paint. Require the original viewport, rather than treating a
    // compositor flush as evidence that the producer rendered SB_TOP.
    let restored_rectangles = selection_rectangles(found.pane)?;
    assert_eq!(
        restored_rectangles, initial_rectangles,
        "terminal native viewport returns to the original measured source geometry"
    );
    let restored_pixel = paint_pixel(found.pane, sample);
    unsafe {
        windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
            found.frame,
            None,
            0,
            0,
            900,
            600,
            windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER
                | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
        )?;
    }
    let resized = selected_text(found.pane)?;
    let resized_pixel = paint_pixel(found.pane, sample);
    println!(
        "native-lifecycle-pixels: initial={painted:#x}; restored={restored_pixel:#x}; resized={resized_pixel:#x}; foreground={:?}; owned={:?}; selection={resized:?}",
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0,
        found.frame.0,
    );
    let raw_frame = found.frame.0 as usize;
    let raw_pane = found.pane.0 as usize;
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
        points[0],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
        points[0],
        false,
    );
    let before_uia = paint_pixel(found.pane, sample);
    let mut start = windows::Win32::Foundation::POINT {
        x: points[0].0,
        y: points[0].1,
    };
    let mut end = windows::Win32::Foundation::POINT {
        x: points[1].0,
        y: points[1].1,
    };
    unsafe {
        windows::Win32::Graphics::Gdi::ClientToScreen(found.pane, &mut start).ok()?;
        windows::Win32::Graphics::Gdi::ClientToScreen(found.pane, &mut end).ok()?;
    }
    let uia = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::UI::Accessibility::*;
        let previous = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        assert!(
            !previous.0.is_null(),
            "physical UIA rectangle observation setup"
        );
        let _dpi = SelectionDpi(previous);
        let a = pattern.RangeFromPoint(windows::Win32::Foundation::POINT {
            x: start.x,
            y: start.y,
        })?;
        let b = pattern.RangeFromPoint(windows::Win32::Foundation::POINT { x: end.x, y: end.y })?;
        a.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &b,
            TextPatternRangeEndpoint_Start,
        )?;
        let hit_text = a.GetText(-1)?.to_string();
        a.Select()?;
        let selected = pattern.GetSelection()?;
        let selection_text = selected.GetElement(0)?.GetText(-1)?.to_string();
        let selection_count = selected.Length()?;
        let supported = pattern.SupportedTextSelection()?;
        let rectangles = a.GetBoundingRectangles()?;
        // UIA client returns a SAFEARRAY of doubles. Bounds below prove actual
        // native range geometry is exposed, not a success-shaped empty array.
        let lower = windows::Win32::System::Ole::SafeArrayGetLBound(rectangles, 1)?;
        let upper = windows::Win32::System::Ole::SafeArrayGetUBound(rectangles, 1)?;
        windows::Win32::System::Ole::SafeArrayDestroy(rectangles)?;
        let add = a.AddToSelection().map_err(|e| e.code());
        let remove = a.RemoveFromSelection().map_err(|e| e.code());
        let pixel = paint_pixel(HWND(raw_pane as *mut _), sample);
        SendMessageW(
            HWND(raw_frame as *mut _),
            WM_COMMAND,
            Some(WPARAM(SPLIT_COMMAND)),
            None,
        );
        let stale_text = a.GetText(-1).map(|s| s.to_string()).map_err(|e| e.code());
        let stale_select = a.Select().map_err(|e| e.code());
        Ok((
            hit_text,
            selection_text,
            selection_count,
            supported,
            upper - lower + 1,
            add,
            remove,
            stale_text,
            stale_select,
            pixel,
        ))
    })?;
    let after_view = query_pattern(found.pane, |pattern| unsafe {
        Ok((
            pattern.SupportedTextSelection()?,
            pattern.GetSelection()?.Length()?,
        ))
    })?;
    // Select a body in the split old column, then replace the file with an
    // IDENTICAL-label presentation. Text equality must not retain an old range.
    let split_points = selection_points(found.pane, false)?;
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONDOWN,
        split_points[0],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_MOUSEMOVE,
        split_points[1],
        true,
    );
    mouse_point(
        found.pane,
        windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP,
        split_points[1],
        false,
    );
    let file = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::UI::Controls::*;
        let saved = pattern.GetSelection()?.GetElement(0)?;
        let text_before = pattern.DocumentRange()?.GetText(-1)?.to_string();
        unsafe extern "system" fn tree(hwnd: HWND, param: LPARAM) -> windows::core::BOOL {
            unsafe {
                if class_name(hwnd) == "SysTreeView32" {
                    *(param.0 as *mut HWND) = hwnd;
                }
                true.into()
            }
        }
        let mut hwnd = HWND::default();
        EnumChildWindows(
            Some(HWND(raw_frame as *mut _)),
            Some(tree),
            LPARAM((&mut hwnd as *mut HWND) as isize),
        )
        .ok()?;
        assert!(!hwnd.is_invalid(), "real owned tree setup");
        let first = SendMessageW(
            hwnd,
            TVM_GETNEXTITEM,
            Some(WPARAM(TVGN_ROOT as usize)),
            None,
        );
        let second = SendMessageW(
            hwnd,
            TVM_GETNEXTITEM,
            Some(WPARAM(TVGN_NEXT as usize)),
            Some(LPARAM(first.0)),
        );
        assert_ne!(second.0, 0, "two identical-label fixture files");
        let switched = SendMessageW(
            hwnd,
            TVM_SELECTITEM,
            Some(WPARAM(TVGN_CARET as usize)),
            Some(LPARAM(second.0)),
        );
        assert_ne!(switched.0, 0, "select real second file");
        let stale = saved
            .GetText(-1)
            .map(|s| s.to_string())
            .map_err(|e| e.code());
        Ok((text_before, stale))
    })?;
    let after_file = query_pattern(found.pane, |pattern| unsafe {
        Ok((
            pattern.DocumentRange()?.GetText(-1)?.to_string(),
            pattern.SupportedTextSelection()?,
            pattern.GetSelection()?.Length()?,
        ))
    })?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(initial, vec![SELECTION_SPAN]);
    assert_eq!(scrolled, vec![SELECTION_SPAN]);
    assert_eq!(resized, vec![SELECTION_SPAN]);
    assert_ne!(painted, unselected);
    assert_eq!(restored_pixel, painted);
    assert_eq!(resized_pixel, painted);
    assert_eq!(uia.0, SELECTION_SPAN);
    assert_eq!(uia.1, SELECTION_SPAN);
    assert_eq!(uia.2, 1);
    assert_eq!(
        uia.3,
        windows::Win32::UI::Accessibility::SupportedTextSelection_Single
    );
    assert!(
        uia.4 >= 4 && uia.4 % 4 == 0,
        "native geometry contains complete rectangles"
    );
    let invalid =
        windows::core::HRESULT(windows::Win32::UI::Accessibility::UIA_E_INVALIDOPERATION as i32);
    let unavailable =
        windows::core::HRESULT(windows::Win32::UI::Accessibility::UIA_E_ELEMENTNOTAVAILABLE as i32);
    assert_eq!(uia.5, Err(invalid));
    assert_eq!(uia.6, Err(invalid));
    assert_eq!(uia.7, Err(unavailable));
    assert_eq!(uia.8, Err(unavailable));
    assert_eq!(before_uia, unselected);
    assert_eq!(
        uia.9, painted,
        "UIA Select repaints the same source highlight from an unselected state"
    );
    assert_eq!(
        after_view,
        (
            windows::Win32::UI::Accessibility::SupportedTextSelection_Single,
            0
        )
    );
    assert_eq!(
        file.0, after_file.0,
        "fixture labels are exactly identical across files"
    );
    assert_eq!(file.1, Err(unavailable));
    assert_eq!(
        (after_file.1, after_file.2),
        (
            windows::Win32::UI::Accessibility::SupportedTextSelection_Single,
            0
        )
    );
    Ok(())
}

#[test]
fn captured_uia_queries_have_a_dedicated_client_process() -> Result<()> {
    if isolated_client("captured_uia_queries_have_a_dedicated_client_process") {
        return Ok(());
    }
    let parent = isolated_owner().expect("UIA test must have an external process owner");
    let (process, found) = launch()?;
    let text = query_range(found.pane, |range| unsafe {
        Ok((std::process::id(), range.GetText(-1)?.to_string()))
    })?;
    assert_eq!(text, (std::process::id(), VISIBLE_LABELS.join("\n")));
    println!("native-uia-owned:{}:{parent}", std::process::id());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    Ok(())
}

#[test]
fn isolated_uia_client_reports_heap_corruption_exit() {
    const TEST: &str = "isolated_uia_client_reports_heap_corruption_exit";
    const FAULT: &str = "native-uia-fault";
    // Use the observed Windows heap-fault status as a child-process fixture.
    // This checks propagation, not a deliberate memory corruption.
    const STATUS: i32 = 0xc0000374u32 as i32;
    if std::env::args().any(|arg| arg == FAULT) {
        std::process::exit(STATUS);
    }
    let child = Command::new(std::env::current_exe().expect("native UIA test executable"))
        .args([TEST, "--exact", "--nocapture", "--skip", FAULT])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start fault-status fixture");
    let pid = child.id();
    let run = child
        .wait_with_output()
        .expect("fault-status fixture output");
    assert_eq!(run.status.code(), Some(STATUS));
    assert_eq!(
        check_isolated_output(TEST, pid, &run),
        Err(format!(
            "isolated UIA test {TEST}, client {pid}, exit {:?}:\n{}\n{}",
            Some(STATUS),
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        ))
    );
}

fn visible_text(pane: HWND) -> Result<Vec<String>> {
    query_pattern(pane, |pattern| unsafe {
        let ranges = pattern.GetVisibleRanges()?;
        (0..ranges.Length()?)
            .map(|index| Ok(ranges.GetElement(index)?.GetText(-1)?.to_string()))
            .collect()
    })
}

fn launch_scroll_capture(name: &str) -> Result<(OwnedViewer, Found)> {
    let fixture = std::env::temp_dir().join(format!("soda-{name}-{}.json", std::process::id()));
    // The measured native viewport holds about 36 source rows. Reuse the scrolling workload.
    let text = (1..=100)
        .map(|index| format!("source row {index}\n"))
        .collect::<String>();
    std::fs::write(
        &fixture,
        json!({
            "ok": true, "command": "diff", "data": [{
                "kind": "file", "path": "visible.txt", "oldContent": text, "newContent": text
            }]
        })
        .to_string(),
    )
    .expect("write visible-range capture");
    let (process, found) = launch_capture(&fixture)?;
    std::fs::remove_file(&fixture).expect("remove consumed visible-range capture");
    Ok((process, found))
}

#[test]
fn captured_visible_range_follows_the_rendered_viewport() -> Result<()> {
    if isolated_client("captured_visible_range_follows_the_rendered_viewport") {
        return Ok(());
    }
    let (process, found) = launch_scroll_capture("visible-range")?;
    let first = visible_text(found.pane).map_err(|error| error.to_string());
    unsafe {
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(SB_BOTTOM.0 as usize)),
            None,
        );
    }
    let mut last_probe = Ok(Vec::new());
    let last = until(|| {
        last_probe = visible_text(found.pane).map_err(|error| error.to_string());
        let ranges = last_probe.as_ref().ok()?;
        (ranges.len() == 1 && ranges[0].ends_with("100   source row 100")).then_some(ranges.clone())
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let actual = first.and_then(|first| {
        let last =
            last.ok_or_else(|| format!("last rendered page was not exposed: {last_probe:?}"))?;
        let first_row = first
            .first()
            .and_then(|range| range.split_whitespace().next())
            .and_then(|value| value.parse::<usize>().ok());
        let last_page_first = last[0]
            .split_whitespace()
            .next()
            .and_then(|value| value.parse::<usize>().ok());
        Ok((
            first.len(),
            last.len(),
            first_row,
            last_page_first.unwrap_or(0) > 1,
            last[0].ends_with("100   source row 100"),
        ))
    });
    assert_eq!(
        actual,
        Ok((1, 1, Some(1), true, true)),
        "visible ranges must expose the first rendered page then the final rendered page, not the whole document"
    );
    Ok(())
}

#[test]
fn captured_document_range_scrolls_to_both_document_edges() -> Result<()> {
    if isolated_client("captured_document_range_scrolls_to_both_document_edges") {
        return Ok(());
    }
    let (process, found) = launch_scroll_capture("uia-scroll")?;
    let pane = found.pane.0 as usize;
    let actual = query_pattern(found.pane, move |pattern| unsafe {
        let document = pattern.DocumentRange()?;
        document.ScrollIntoView(false)?;
        let mut last_probe = Ok(Vec::new());
        let bottom = until(|| {
            last_probe = visible_text(HWND(pane as *mut _));
            let ranges = last_probe.as_ref().ok()?;
            (ranges.len() == 1 && ranges[0].ends_with("100   source row 100"))
                .then_some(ranges.clone())
        })
        .ok_or_else(|| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("UIA bottom viewport did not render: {last_probe:?}"),
            )
        })?;
        document.ScrollIntoView(true)?;
        let top = until(|| {
            last_probe = visible_text(HWND(pane as *mut _));
            let ranges = last_probe.as_ref().ok()?;
            (ranges.len() == 1 && ranges[0].starts_with("1   source row 1\n"))
                .then_some(ranges.clone())
        })
        .ok_or_else(|| {
            windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("UIA top viewport did not render: {last_probe:?}"),
            )
        })?;
        Ok((
            bottom[0]
                .split_whitespace()
                .next()
                .and_then(|number| number.parse::<usize>().ok())
                .is_some_and(|row| row > 1),
            top[0].starts_with("1   source row 1\n"),
            document
                .GetText(-1)?
                .to_string()
                .ends_with("100   source row 100"),
        ))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((true, true, true)),
        "UIA range scrolling changes the measured viewport without changing document endpoints"
    );
    Ok(())
}

#[test]
fn captured_scroll_pattern_controls_the_measured_viewport() -> Result<()> {
    if isolated_client("captured_scroll_pattern_controls_the_measured_viewport") {
        return Ok(());
    }
    let (process, found) = launch_scroll_capture("scroll-pattern")?;
    let mut extent = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_RANGE | SIF_PAGE,
        ..Default::default()
    };
    unsafe { GetScrollInfo(found.pane, SB_VERT, &mut extent)? };
    let expected_view = f64::from(extent.nPage) / f64::from(extent.nMax - extent.nMin + 1) * 100.0;
    let raw_pane = found.pane.0 as usize;
    let actual = query_native_pattern(
        found.pane,
        UIA_ScrollPatternId,
        move |pattern: &IUIAutomationScrollPattern| unsafe {
            let vertical = pattern.CurrentVerticallyScrollable()?.as_bool();
            let horizontal = pattern.CurrentHorizontallyScrollable()?.as_bool();
            let horizontal_percent = pattern.CurrentHorizontalScrollPercent()?;
            let horizontal_view = pattern.CurrentHorizontalViewSize()?;
            let view = pattern.CurrentVerticalViewSize()?;
            pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0)?;
            let mut last_probe = Ok(Vec::new());
            let bottom = until(|| {
                last_probe = visible_text(HWND(raw_pane as *mut _));
                let ranges = last_probe.as_ref().ok()?;
                (ranges.len() == 1 && ranges[0].ends_with("100   source row 100")).then_some(true)
            })
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("ScrollPattern bottom: {last_probe:?}"),
                )
            })?;
            let bottom_percent = pattern.CurrentVerticalScrollPercent()?;
            pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, 0.0)?;
            let top = until(|| {
                last_probe = visible_text(HWND(raw_pane as *mut _));
                let ranges = last_probe.as_ref().ok()?;
                (ranges.len() == 1 && ranges[0].starts_with("1   source row 1\n")).then_some(true)
            })
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("ScrollPattern top: {last_probe:?}"),
                )
            })?;
            let top_percent = pattern.CurrentVerticalScrollPercent()?;
            pattern.Scroll(ScrollAmount_NoAmount, ScrollAmount_LargeIncrement)?;
            let page = until(|| {
                last_probe = visible_text(HWND(raw_pane as *mut _));
                let ranges = last_probe.as_ref().ok()?;
                let first_row = ranges
                    .first()?
                    .split_whitespace()
                    .next()?
                    .parse::<usize>()
                    .ok()?;
                (first_row > 1 && !ranges[0].ends_with("100   source row 100")).then_some(true)
            })
            .ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    format!("ScrollPattern page: {last_probe:?}"),
                )
            })?;
            Ok((
                vertical,
                horizontal,
                horizontal_percent,
                horizontal_view,
                view,
                bottom_percent,
                top_percent,
                bottom,
                top,
                page,
            ))
        },
    )
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((
            true,
            false,
            UIA_ScrollPatternNoScroll,
            100.0,
            expected_view,
            100.0,
            0.0,
            true,
            true,
            true
        )),
        "ScrollPattern reports measured extent and applies percent/page requests to the same native viewport"
    );
    Ok(())
}

#[test]
fn captured_scroll_pattern_reports_invalid_requests_and_keeps_its_position() -> Result<()> {
    if isolated_client("captured_scroll_pattern_reports_invalid_requests_and_keeps_its_position") {
        return Ok(());
    }
    let (process, found) = launch_scroll_capture("scroll-errors")?;
    let actual = query_native_pattern(
        found.pane,
        UIA_ScrollPatternId,
        |pattern: &IUIAutomationScrollPattern| unsafe {
            let errors = vec![
                pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, f64::NAN),
                pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, 101.0),
                pattern.SetScrollPercent(UIA_ScrollPatternNoScroll, -2.0),
                pattern.SetScrollPercent(50.0, UIA_ScrollPatternNoScroll),
            ]
            .into_iter()
            .map(|result| result.map_err(|error| error.code().0))
            .collect::<Vec<_>>();
            Ok((errors, pattern.CurrentVerticalScrollPercent()?))
        },
    )
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let invalid_argument = 0x80070057u32 as i32;
    let invalid_operation = windows::Win32::UI::Accessibility::UIA_E_INVALIDOPERATION as i32;
    assert_eq!(
        actual,
        Ok((
            vec![
                Err(invalid_argument),
                Err(invalid_argument),
                Err(invalid_argument),
                Err(invalid_operation)
            ],
            0.0
        )),
        "invalid percentages and unsupported axes return their exact UIA errors and preserve the top position"
    );
    Ok(())
}

#[test]
fn captured_document_range_identifies_its_native_pane() -> Result<()> {
    if isolated_client("captured_document_range_identifies_its_native_pane") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let raw_frame = found.frame.0 as usize;
    let raw_pane = found.pane.0 as usize;
    let actual = query_range(found.pane, move |range| unsafe {
        let cloned = range
            .Clone()
            .map_err(|error| windows::core::Error::new(error.code(), format!("Clone: {error}")))?;
        let refreshed = query(HWND(raw_frame as *mut _), HWND(raw_pane as *mut _))?;
        Ok(vec![
            range
                .GetEnclosingElement()
                .map_err(|error| {
                    windows::core::Error::new(error.code(), format!("original owner: {error}"))
                })?
                .CurrentClassName()?
                .to_string(),
            cloned
                .GetEnclosingElement()
                .map_err(|error| {
                    windows::core::Error::new(error.code(), format!("cloned owner: {error}"))
                })?
                .CurrentClassName()?
                .to_string(),
            refreshed.document,
            refreshed.pattern_error,
        ])
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok(vec![
            "SodaNativeDiffPane".to_owned(),
            "SodaNativeDiffPane".to_owned(),
            VISIBLE_LABELS.join("\n"),
            String::new(),
        ]),
        "ranges must identify their native pane after another client reads the same complete document"
    );
    Ok(())
}

#[test]
fn captured_document_range_reports_read_only_text() -> Result<()> {
    if isolated_client("captured_document_range_reports_read_only_text") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let actual = query_range(found.pane, |range| unsafe {
        bool::try_from(&range.GetAttributeValue(UIA_IsReadOnlyAttributeId)?)
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }

    assert_eq!(
        actual,
        Ok(true),
        "captured pane text is explicitly read-only"
    );
    Ok(())
}

#[test]
fn captured_character_endpoints_preserve_native_clusters() -> Result<()> {
    if isolated_client("captured_character_endpoints_preserve_native_clusters") {
        return Ok(());
    }
    let (process, found) = launch_character_capture()?;
    let actual = query_range(found.pane, |document| unsafe {
        let range = document.Clone()?;
        range.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        let mut units = Vec::new();
        for _ in CHARACTER_UNITS {
            let moved =
                range.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1)?;
            units.push((moved, range.GetText(-1)?.to_string()));
            range.MoveEndpointByRange(
                TextPatternRangeEndpoint_Start,
                &range,
                TextPatternRangeEndpoint_End,
            )?;
        }
        let at_end =
            range.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Character, 1)?;
        let backwards = range.MoveEndpointByUnit(
            TextPatternRangeEndpoint_Start,
            TextUnit_Character,
            i32::MIN,
        )?;
        let restored = range.GetText(-1)?.to_string();
        range.ExpandToEnclosingUnit(TextUnit_Character)?;
        let first = range.GetText(-1)?.to_string();
        range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, 5)?;
        range.ExpandToEnclosingUnit(TextUnit_Character)?;
        let supplementary = range.GetText(-1)?.to_string();
        range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, 1)?;
        range.ExpandToEnclosingUnit(TextUnit_Character)?;
        Ok((
            units,
            at_end,
            backwards,
            restored,
            first,
            supplementary,
            range.GetText(-1)?.to_string(),
            document.GetText(-1)?.to_string(),
        ))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let full = CHARACTER_UNITS.concat();
    assert_eq!(
        actual,
        Ok((
            CHARACTER_UNITS.map(|unit| (1, unit.to_owned())).to_vec(),
            0,
            -(CHARACTER_UNITS.len() as i32),
            full.clone(),
            "1".to_owned(),
            "\u{1f600}".to_owned(),
            "e\u{301}".to_owned(),
            full,
        )),
        "native character navigation preserves surrogate, combining and Indic clusters, bidi source order and attached controls"
    );
    Ok(())
}

#[test]
fn captured_character_ranges_move_without_changing_source_text() -> Result<()> {
    if isolated_client("captured_character_ranges_move_without_changing_source_text") {
        return Ok(());
    }
    let (process, found) = launch_character_capture()?;
    let actual = query_range(found.pane, |document| unsafe {
        let range = document.Clone()?;
        let zero = range.Move(TextUnit_Character, 0)?;
        let unchanged = range.GetText(-1)?.to_string();
        let next = range.Move(TextUnit_Character, 5)?;
        let supplementary = range.GetText(-1)?.to_string();
        let next_cluster = range.Move(TextUnit_Character, 1)?;
        let combining = range.GetText(-1)?.to_string();
        let to_end = range.Move(TextUnit_Character, i32::MAX)?;
        let last = range.GetText(-1)?.to_string();
        let to_start = range.Move(TextUnit_Character, i32::MIN)?;
        let first = range.GetText(-1)?.to_string();
        range.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            &range,
            TextPatternRangeEndpoint_Start,
        )?;
        let insertion = range.Move(TextUnit_Character, 1)?;
        let collapsed = range.GetText(-1)?.to_string();
        range.ExpandToEnclosingUnit(TextUnit_Character)?;
        Ok((
            (
                zero,
                unchanged,
                next,
                supplementary,
                next_cluster,
                combining,
            ),
            (to_end, last, to_start, first, insertion, collapsed),
            (
                range.GetText(-1)?.to_string(),
                document.GetText(-1)?.to_string(),
            ),
        ))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let full = CHARACTER_UNITS.concat();
    assert_eq!(
        actual,
        Ok((
            (
                0,
                full.clone(),
                5,
                "\u{1f600}".to_owned(),
                1,
                "e\u{301}".to_owned()
            ),
            (
                8,
                "\u{915}\u{94d}\u{937}\u{200e}".to_owned(),
                -14,
                "1".to_owned(),
                1,
                String::new()
            ),
            (" ".to_owned(), full),
        )),
        "range movement normalizes one native character, clamps actual counts and preserves degenerate ranges and independent source text"
    );
    Ok(())
}

// The independent Uniscribe probe and Windows UIA character contract define these
// clusters. Control characters attach to a neighboring unit, not a separate step.
const CHARACTER_UNITS: [&str; 15] = [
    "1",
    " ",
    " ",
    " ",
    "a",
    "\u{1f600}",
    "e\u{301}",
    "\u{5d0}",
    "\u{5d1}\t",
    "z\n",
    "2",
    " ",
    " ",
    " ",
    "\u{915}\u{94d}\u{937}\u{200e}",
];

fn launch_character_capture() -> Result<(OwnedViewer, Found)> {
    let fixture = std::env::temp_dir().join(format!("soda-character-{}.json", std::process::id()));
    let text = "a\u{1f600}e\u{301}\u{5d0}\u{5d1}\tz\n\u{915}\u{94d}\u{937}\u{200e}\n";
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "characters.txt",
            "oldContent": text,
            "newContent": text
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write native character capture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove loaded native character capture");
    result
}

fn launch_word_capture() -> Result<(OwnedViewer, Found)> {
    let fixture = std::env::temp_dir().join(format!("soda-word-{}.json", std::process::id()));
    let text = "Hello,  world!\tNext\n";
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "words.txt",
            "oldContent": text,
            "newContent": text
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write native word capture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove native word capture");
    result
}

#[test]
fn captured_range_moves_endpoints_to_document_boundaries() -> Result<()> {
    if isolated_client("captured_range_moves_endpoints_to_document_boundaries") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let actual = query_range(found.pane, |document| unsafe {
        let mut results = Vec::new();
        // UIA promotes unsupported larger units only. Word and Format use the
        // native linguistic boundaries; Page promotes to Document.
        for unit in [
            TextUnit_Format,
            TextUnit_Word,
            TextUnit_Line,
            TextUnit_Paragraph,
            TextUnit_Page,
            TextUnit_Document,
        ] {
            let range = document.Clone()?;
            let mut moves = Vec::new();
            for (endpoint, count) in [
                (TextPatternRangeEndpoint_Start, 0),
                (TextPatternRangeEndpoint_End, i32::MIN),
                (TextPatternRangeEndpoint_Start, i32::MAX),
                (TextPatternRangeEndpoint_End, -1),
                (TextPatternRangeEndpoint_End, 1),
                (TextPatternRangeEndpoint_End, i32::MAX),
                (TextPatternRangeEndpoint_Start, 1),
                (TextPatternRangeEndpoint_Start, -1),
                (TextPatternRangeEndpoint_Start, i32::MIN),
            ] {
                let moved = range.MoveEndpointByUnit(endpoint, unit, count)?;
                moves.push((moved, range.GetText(-1)?.to_string()));
            }
            results.push((moves, document.GetText(-1)?.to_string()));
        }
        Ok(results)
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let full = VISIBLE_LABELS.join("\n");
    let expected_document = (
        vec![
            (0, full.clone()),
            (-1, String::new()),
            (1, String::new()),
            (-1, String::new()),
            (1, full.clone()),
            (0, full.clone()),
            (1, String::new()),
            (-1, full.clone()),
            (0, full.clone()),
        ],
        full.clone(),
    );
    let expected_word = (
        vec![
            (0, full.clone()),
            (-8, String::new()),
            (8, String::new()),
            (-1, String::new()),
            (1, "three".to_owned()),
            (0, "three".to_owned()),
            (1, String::new()),
            (-1, "three".to_owned()),
            (-7, full.clone()),
        ],
        full.clone(),
    );
    let last = VISIBLE_LABELS[3].to_owned();
    let expected_paragraph = (
        vec![
            (0, full.clone()),
            (-4, String::new()),
            (4, String::new()),
            (-1, String::new()),
            (1, last.clone()),
            (0, last.clone()),
            (1, String::new()),
            (-1, last),
            (-3, full.clone()),
        ],
        full,
    );
    assert_eq!(
        actual,
        Ok(vec![
            expected_word.clone(),
            expected_word,
            expected_paragraph.clone(),
            expected_paragraph.clone(),
            expected_document.clone(),
            expected_document,
        ]),
        "document endpoint movement reports actual units, clamps at both boundaries, collapses crossing endpoints and preserves independent clones"
    );
    Ok(())
}

#[test]
fn captured_range_expands_smaller_units_to_the_next_supported_unit() -> Result<()> {
    if isolated_client("captured_range_expands_smaller_units_to_the_next_supported_unit") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let actual = query_range(found.pane, |document| unsafe {
        let mut text = Vec::new();
        for unit in [
            TextUnit_Format,
            TextUnit_Word,
            TextUnit_Line,
            TextUnit_Paragraph,
            TextUnit_Page,
            TextUnit_Document,
        ] {
            let range = document.Clone()?;
            range.MoveEndpointByRange(
                TextPatternRangeEndpoint_End,
                document,
                TextPatternRangeEndpoint_Start,
            )?;
            range.ExpandToEnclosingUnit(unit)?;
            text.push(range.GetText(-1)?.to_string());
        }
        Ok(text)
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok(vec![
            "1   ".to_owned(),
            "1   ".to_owned(),
            format!("{}\n", VISIBLE_LABELS[0]),
            format!("{}\n", VISIBLE_LABELS[0]),
            VISIBLE_LABELS.join("\n"),
            VISIBLE_LABELS.join("\n"),
        ]),
        "UIA expansion uses native Word boundaries for Format and Word and preserves larger-unit promotion"
    );
    Ok(())
}

#[test]
fn captured_range_uses_linguistic_words_and_format_promotion() -> Result<()> {
    if isolated_client("captured_range_uses_linguistic_words_and_format_promotion") {
        return Ok(());
    }
    let (process, found) = launch_word_capture()?;
    let actual = query_range(found.pane, |document| unsafe {
        let word = document.Clone()?;
        word.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        let first_move = word.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Word, 1)?;
        let first = word.GetText(-1)?.to_string();
        let second_move =
            word.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Word, 1)?;
        let first_two = word.GetText(-1)?.to_string();

        let format = document.Clone()?;
        format.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        format.ExpandToEnclosingUnit(TextUnit_Format)?;
        let format_text = format.GetText(-1)?.to_string();

        Ok(((first_move, first), (second_move, first_two), format_text))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((
            (1, "1   ".to_owned()),
            (1, "1   Hello,  ".to_owned()),
            "1   ".to_owned(),
        )),
        "UIA Word uses linguistic units with trailing separators and Format promotes to the same boundaries"
    );
    Ok(())
}

#[test]
fn captured_range_moves_paragraphs_with_exact_separators() -> Result<()> {
    if isolated_client("captured_range_moves_paragraphs_with_exact_separators") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let actual = query_range(found.pane, |document| unsafe {
        let range = document.Clone()?;
        let mut results = Vec::new();
        for count in [1, i32::MAX, 1, i32::MIN] {
            let moved = range.Move(TextUnit_Paragraph, count)?;
            results.push((moved, range.GetText(-1)?.to_string()));
        }
        let moved =
            range.MoveEndpointByUnit(TextPatternRangeEndpoint_End, TextUnit_Paragraph, i32::MAX)?;
        results.push((moved, range.GetText(-1)?.to_string()));
        Ok((results, document.GetText(-1)?.to_string()))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    let full = VISIBLE_LABELS.join("\n");
    assert_eq!(
        actual,
        Ok((
            vec![
                (1, format!("{}\n", VISIBLE_LABELS[1])),
                (2, VISIBLE_LABELS[3].to_owned()),
                (0, VISIBLE_LABELS[3].to_owned()),
                (-3, format!("{}\n", VISIBLE_LABELS[0])),
                (3, full.clone()),
            ],
            full,
        )),
        "paragraph movement retains label separators, clamps actual counts and leaves the original document range unchanged"
    );
    Ok(())
}

/// 1024 ASCII A's. Consolas 16 needs more than a default CW_USEDEFAULT pane width to stay on one line. The independent oracle asserts wrap.
fn wrap_source_line() -> String {
    "A".repeat(1024)
}

fn pane_size_dip(pane: HWND) -> Result<(f32, f32)> {
    unsafe {
        let previous = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let result = (|| {
            let mut rect = RECT::default();
            GetClientRect(pane, &mut rect)?;
            let dpi = GetDpiForWindow(pane);
            if dpi == 0 {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "GetDpiForWindow returned 0",
                ));
            }
            if rect.right <= 0 || rect.bottom <= 0 {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005u32 as i32),
                    "pane client size is not positive",
                ));
            }
            Ok((
                rect.right as f32 * 96.0 / dpi as f32,
                rect.bottom as f32 * 96.0 / dpi as f32,
            ))
        })();
        if !previous.0.is_null() {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(previous);
        }
        result
    }
}

fn independent_visual_lines(label: &str, width_dip: f32, height_dip: f32) -> Result<Vec<String>> {
    let utf16: Vec<u16> = label.encode_utf16().collect();
    // SAFETY: The test owns these DirectWrite objects and stack metric structs.
    unsafe {
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format = write.CreateTextFormat(
            w!("Consolas"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            16.0,
            w!("en-US"),
        )?;
        let layout = write.CreateTextLayout(&utf16, &format, width_dip, height_dip)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        if metrics.lineCount < 2 {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                format!("independent wrap of pane width {width_dip} did not split the label"),
            ));
        }
        let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
        let mut actual = 0u32;
        layout.GetLineMetrics(Some(&mut lines), &mut actual)?;
        if actual != metrics.lineCount {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80004005u32 as i32),
                "independent line metric count did not match GetMetrics",
            ));
        }
        let mut texts = Vec::new();
        let mut start = 0usize;
        for line in lines {
            let end = start + line.length as usize;
            texts.push(label[start..end].to_owned());
            start = end;
        }
        Ok(texts)
    }
}

fn independent_first_visual_line(label: &str, width_dip: f32, height_dip: f32) -> Result<String> {
    let mut lines = independent_visual_lines(label, width_dip, height_dip)?;
    Ok(lines.remove(0))
}

fn launch_wrap_capture() -> Result<(OwnedViewer, Found)> {
    let fixture = std::env::temp_dir().join(format!("soda-wrap-{}.json", std::process::id()));
    let text = format!("{}\n", wrap_source_line());
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "wrap.txt",
            "oldContent": text,
            "newContent": text
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write wrap capture");
    let result = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove wrap capture");
    result
}

#[test]
fn captured_range_expands_wrapped_visual_lines() -> Result<()> {
    if isolated_client("captured_range_expands_wrapped_visual_lines") {
        return Ok(());
    }
    let (process, found) = launch_wrap_capture()?;
    let label = format!("1   {}", wrap_source_line());
    let actual = query_range(found.pane, |document| unsafe {
        let line = document.Clone()?;
        line.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        line.ExpandToEnclosingUnit(TextUnit_Line)?;
        let paragraph = document.Clone()?;
        paragraph.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        paragraph.ExpandToEnclosingUnit(TextUnit_Paragraph)?;
        Ok((
            line.GetText(-1)?.to_string(),
            paragraph.GetText(-1)?.to_string(),
            document.GetText(-1)?.to_string(),
        ))
    })
    .map_err(|error| error.to_string());
    let (width_dip, height_dip) = pane_size_dip(found.pane)?;
    let first_line = independent_first_visual_line(&label, width_dip, height_dip)?;
    assert_ne!(
        first_line, label,
        "independent DirectWrite wrap of the pane width must split the label"
    );
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((first_line, label.clone(), label)),
        "UIA Line expansion must match an independent DirectWrite wrap of the measured pane width, not the paragraph"
    );
    Ok(())
}

#[test]
fn captured_range_moves_wrapped_visual_lines() -> Result<()> {
    if isolated_client("captured_range_moves_wrapped_visual_lines") {
        return Ok(());
    }
    let (process, found) = launch_wrap_capture()?;
    let label = format!("1   {}", wrap_source_line());
    let actual = query_range(found.pane, |document| unsafe {
        let first = document.Clone()?;
        first.MoveEndpointByRange(
            TextPatternRangeEndpoint_End,
            document,
            TextPatternRangeEndpoint_Start,
        )?;
        first.ExpandToEnclosingUnit(TextUnit_Line)?;
        let range = document.Clone()?;
        let moved = range.Move(TextUnit_Line, 1)?;
        Ok((
            first.GetText(-1)?.to_string(),
            moved,
            range.GetText(-1)?.to_string(),
        ))
    })
    .map_err(|error| error.to_string());
    let (width_dip, height_dip) = pane_size_dip(found.pane)?;
    let lines = independent_visual_lines(&label, width_dip, height_dip)?;
    let second = lines[1].clone();
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((lines[0].clone(), 1, second)),
        "UIA Line movement must land on the next independent DirectWrite visual line"
    );
    Ok(())
}

#[test]
fn captured_ranges_compare_and_restore_document_endpoints() -> Result<()> {
    if isolated_client("captured_ranges_compare_and_restore_document_endpoints") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let actual = query_range(found.pane, |range| unsafe {
        let clone = range.Clone()?;
        let equal = range.Compare(&clone)?.as_bool();
        range.MoveEndpointByRange(
            TextPatternRangeEndpoint_Start,
            &clone,
            TextPatternRangeEndpoint_End,
        )?;
        let collapsed = range.GetText(-1)?.to_string();
        let distinct = !range.Compare(&clone)?.as_bool();
        let after = range.CompareEndpoints(
            TextPatternRangeEndpoint_Start,
            &clone,
            TextPatternRangeEndpoint_Start,
        )? > 0;
        let same_end = range.CompareEndpoints(
            TextPatternRangeEndpoint_End,
            &clone,
            TextPatternRangeEndpoint_End,
        )? == 0;
        range.ExpandToEnclosingUnit(TextUnit_Document)?;
        Ok((
            equal,
            collapsed,
            distinct,
            after,
            same_end,
            range.GetText(-1)?.to_string(),
            clone.GetText(-1)?.to_string(),
        ))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        actual,
        Ok((
            true,
            String::new(),
            true,
            true,
            true,
            VISIBLE_LABELS.join("\n"),
            VISIBLE_LABELS.join("\n")
        )),
        "a cloned range retains independent endpoints while document expansion restores the complete text"
    );
    Ok(())
}

#[test]
fn captured_pane_exposes_drawn_row_labels() -> Result<()> {
    if isolated_client("captured_pane_exposes_drawn_row_labels") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let probe = query(found.frame, found.pane)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }

    let missing: Vec<&str> = VISIBLE_LABELS
        .into_iter()
        .filter(|label| !probe.document.contains(label))
        .collect();
    let tree_item = probe.names.iter().any(|name| name == "a.txt");
    assert!(
        missing.is_empty(),
        "diff pane TextPattern must expose the four drawn unified labels {VISIBLE_LABELS:?}; missing {missing:?}; class {}; name {:?}; document {:?}; pattern {}; descendant names include a.txt={tree_item}; names {:?}; names error {}",
        probe.pane_class,
        probe.pane_name,
        probe.document,
        probe.pattern_error,
        probe.names,
        probe.names_error
    );
    Ok(())
}

#[test]
fn captured_range_rejects_a_different_document_provider() -> Result<()> {
    if isolated_client("captured_range_rejects_a_different_document_provider") {
        return Ok(());
    }
    let (first_process, first) = launch()?;
    let (second_process, second) = launch()?;
    let second_pane = second.pane.0 as usize;
    let actual = query_range(first.pane, move |range| unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let pane = admit_element(&automation, HWND(second_pane as *mut _), "second pane")?;
        let pattern = pane.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
        let other = pattern.DocumentRange()?;
        let result = range.MoveEndpointByRange(
            TextPatternRangeEndpoint_Start,
            &other,
            TextPatternRangeEndpoint_End,
        );
        Ok((
            result.map_err(|error| error.code().0),
            range.GetText(-1)?.to_string(),
        ))
    })
    .map_err(|error| error.to_string());
    unsafe {
        PostMessageW(Some(first.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        PostMessageW(Some(second.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(first_process.0, 10_000), WAIT_OBJECT_0);
        assert_eq!(WaitForSingleObject(second_process.0, 10_000), WAIT_OBJECT_0);
    }
    // E_INVALIDARG is the platform contract for a target from another text provider.
    assert_eq!(
        actual,
        Ok((Err(0x80070057u32 as i32), VISIBLE_LABELS.join("\n"))),
        "a foreign range must return E_INVALIDARG and preserve this document's endpoints"
    );
    Ok(())
}

fn label_count(document: &str, label: &str) -> usize {
    document.matches(label).count()
}

#[test]
fn captured_split_pane_exposes_both_side_labels() -> Result<()> {
    if isolated_client("captured_split_pane_exposes_both_side_labels") {
        return Ok(());
    }
    let (process, found) = launch()?;
    let unified = query(found.frame, found.pane)?;
    unsafe {
        // The command handler flips the split flag before it returns. The next UIA query must publish that snapshot.
        SendMessageW(
            found.frame,
            WM_COMMAND,
            Some(WPARAM(SPLIT_COMMAND)),
            Some(LPARAM(0)),
        );
    }
    let split = query(found.frame, found.pane)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    let mut failures = Vec::new();
    if label_count(&unified.document, "1   one") != 1 {
        failures.push(format!(
            "unified document must expose one context label before split; saw {}; document {:?}; pattern {}",
            label_count(&unified.document, "1   one"),
            unified.document,
            unified.pattern_error
        ));
    }
    for (label, count) in SPLIT_SIDE_COUNTS {
        let saw = label_count(&split.document, label);
        if saw != count {
            failures.push(format!(
                "split document must expose {label:?} {count} times; saw {saw}"
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{}; split document {:?}; pattern {}; unified document {:?}",
        failures.join("; "),
        split.document,
        split.pattern_error,
        unified.document
    );
    Ok(())
}

#[test]
fn captured_nul_document_range_reaches_final_source_text() -> Result<()> {
    if isolated_client("captured_nul_document_range_reaches_final_source_text") {
        return Ok(());
    }
    let fixture = std::env::temp_dir().join(format!(
        "soda-nul-range-boundary-{}.json",
        std::process::id()
    ));
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "u.txt",
            "oldContent": "a\u{0}\tb\n",
            "newContent": "a\u{0}\tB\n"
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write NUL range capture");
    let (process, found) = launch_capture(&fixture)?;
    let (document, tail, to_end, from_end) = query_range(found.pane, |range| unsafe {
        let document = range.GetText(-1)?.to_vec();
        let tail = range.Clone()?;
        let to_end =
            tail.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Document, 1)?;
        let from_end =
            tail.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1)?;
        Ok((document, tail.GetText(-1)?.to_vec(), to_end, from_end))
    })?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    std::fs::remove_file(&fixture).expect("remove NUL range capture");
    println!(
        "native-nul-boundary:{}",
        json!({
            "documentUtf16": document,
            "tailUtf16": tail,
            "toEnd": to_end,
            "fromEnd": from_end
        })
    );
    assert_eq!(to_end, 1);
    assert_eq!(from_end, -1);
    assert_eq!(
        tail,
        "B".encode_utf16().collect::<Vec<_>>(),
        "endpoint navigation must reach the final source after both embedded NULs"
    );
    Ok(())
}

#[test]
fn captured_nul_get_text_reports_counted_return_in_owned_log() -> Result<()> {
    if isolated_client("captured_nul_get_text_reports_counted_return_in_owned_log") {
        return Ok(());
    }
    let fixture =
        std::env::temp_dir().join(format!("soda-nul-return-log-{}.json", std::process::id()));
    std::fs::write(
        &fixture,
        json!({
            "ok": true,
            "command": "diff",
            "schemaVersion": 2,
            "data": [{
                "kind": "file",
                "path": "u.txt",
                "oldContent": "a\u{0}\tb\n",
                "newContent": "a\u{0}\tB\n"
            }]
        })
        .to_string(),
    )
    .expect("write NUL diagnostic capture");
    let (process, found) = launch_capture(&fixture)?;
    let client_units = query_range(found.pane, |range| unsafe {
        Ok(range.GetText(-1)?.to_vec())
    })?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        if WaitForSingleObject(process.0, 10_000) != WAIT_OBJECT_0 {
            return Err(windows::core::Error::new(
                windows::Win32::Foundation::E_FAIL,
                "NUL diagnostic viewer did not finish after close",
            ));
        }
    }
    let log = std::fs::read_to_string(&process.2).expect("read owned NUL diagnostic log");
    std::fs::remove_file(&fixture).expect("remove NUL diagnostic capture");
    let expected_units = NUL_TAB_LABELS.join("\n").encode_utf16().count();
    let expected_message = format!("native UIA GetText: maxLength=-1 utf16={expected_units}");
    let entries: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("owned native diagnostic JSON"))
        .collect();
    println!(
        "native-nul-return:{}",
        json!({ "clientUtf16": client_units, "ownedLog": entries })
    );
    assert!(
        entries.iter().any(|entry| {
            entry["command"] == "vdiff"
                && entry["event"] == "text-boundary"
                && entry["message"]
                    .as_str()
                    .is_some_and(|message| message.starts_with(&expected_message))
        }),
        "owned native log must report the actual returned BSTR count; client UTF16={client_units:?}; log={log:?}"
    );
    Ok(())
}

#[test]
fn captured_pane_exposes_embedded_nul_and_tab() -> Result<()> {
    let fixture = std::env::temp_dir().join(format!("soda-nul-tab-{}.json", std::process::id()));
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "u.txt",
            "oldContent": "a\u{0}\tb\n",
            "newContent": "a\u{0}\tB\n"
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write NUL and tab capture");
    let (process, found) = launch_capture(&fixture)?;
    let probe = query(found.frame, found.pane)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    let _ = std::fs::remove_file(&fixture);
    let missing: Vec<&str> = NUL_TAB_LABELS
        .into_iter()
        .filter(|label| !probe.document.contains(label))
        .collect();
    assert!(
        missing.is_empty(),
        "diff pane document must keep embedded NUL and tab in {NUL_TAB_LABELS:?}; missing {missing:?}; document {:?}; pattern {}",
        probe.document,
        probe.pattern_error
    );
    Ok(())
}

#[test]
fn captured_pane_exposes_tab_without_nul() -> Result<()> {
    if isolated_client("captured_pane_exposes_tab_without_nul") {
        return Ok(());
    }
    let fixture = std::env::temp_dir().join(format!("soda-tab-{}.json", std::process::id()));
    let capture = json!({
        "ok": true,
        "command": "diff",
        "schemaVersion": 2,
        "data": [{
            "kind": "file",
            "path": "u.txt",
            "oldContent": "a\tb\n",
            "newContent": "a\tB\n"
        }]
    });
    std::fs::write(&fixture, capture.to_string()).expect("write tab capture");
    let (process, found) = launch_capture(&fixture)?;
    let probe = query(found.frame, found.pane)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    let _ = std::fs::remove_file(&fixture);
    let missing: Vec<&str> = TAB_LABELS
        .into_iter()
        .filter(|label| !probe.document.contains(label))
        .collect();
    assert!(
        missing.is_empty(),
        "diff pane document must keep a tab in {TAB_LABELS:?}; missing {missing:?}; document {:?}; pattern {}",
        probe.document,
        probe.pattern_error
    );
    Ok(())
}

#[test]
fn captured_pane_preserves_unicode_source_order() -> Result<()> {
    if isolated_client("captured_pane_preserves_unicode_source_order") {
        return Ok(());
    }
    let fixture = std::env::temp_dir().join(format!("soda-unicode-{}.json", std::process::id()));
    let old = "emoji \u{1f680}\te\u{301} \u{5d0}\u{5d1}\u{5d2}\r\n";
    let new = "emoji \u{1f680}\te\u{301} \u{5d0}\u{5d1}\u{5d3}\r\n";
    std::fs::write(
        &fixture,
        json!({
            "ok": true, "command": "diff", "schemaVersion": 2,
            "data": [{
                "kind": "file", "path": "unicode.txt",
                "oldContent": old, "newContent": new
            }]
        })
        .to_string(),
    )
    .expect("write Unicode capture");
    let (process, found) = launch_capture(&fixture)?;
    std::fs::remove_file(&fixture).expect("remove consumed Unicode capture");
    let probe = query(found.frame, found.pane)?;
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        probe.document,
        format!(
            "1 - {}\n1 + {}",
            old.trim_end_matches(['\r', '\n']),
            new.trim_end_matches(['\r', '\n'])
        ),
        "pane text must retain surrogate pairs, combining spelling, tab and bidi source order; {}",
        probe.pattern_error
    );
    Ok(())
}

#[test]
fn captured_change_buttons_navigate_real_changes_in_both_views() -> Result<()> {
    if isolated_client("captured_change_buttons_navigate_real_changes_in_both_views") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let old = (1..=220)
        .map(|line| format!("context {line}\n"))
        .collect::<String>();
    let new = old
        .replace("context 20\n", "changed twenty\n")
        .replace("context 90\n", "changed ninety\n")
        .replace("context 150\n", "changed one-fifty\n");
    let fixture = std::env::temp_dir().join(format!(
        "soda-change-navigation-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &fixture,
        json!({"ok":true,"command":"diff","data":[
            {"kind":"file","path":"changes.txt","oldContent":old,"newContent":new}
        ]})
        .to_string(),
    )
    .expect("independent three-change source");
    let launched = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove consumed change fixture");
    let (process, found) = launched?;
    let frame = found.frame.0 as usize;
    let pane_handle = found.pane.0 as usize;
    let observation = query_pattern(found.pane, move |_| unsafe {
        use windows::Win32::System::Variant::VARIANT;
        use windows::Win32::UI::Accessibility::*;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = automation.ElementFromHandle(HWND(frame as *mut _))?;
        let button = |name: &str| {
            frame
                .FindFirst(
                    TreeScope_Descendants,
                    &automation
                        .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?,
                )
                .map_err(|error| {
                    windows::core::Error::new(
                        windows::Win32::Foundation::E_FAIL,
                        format!("required change-navigation toolbar button {name}: {error}"),
                    )
                })
        };
        let invoke = |name: &str| -> Result<()> {
            button(name)?
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke()
        };
        let visible = || -> Result<String> {
            let pane = frame.FindFirst(
                TreeScope_Descendants,
                &automation.CreatePropertyCondition(
                    UIA_ClassNamePropertyId,
                    &VARIANT::from("SodaNativeDiffPane"),
                )?,
            )?;
            let pattern =
                pane.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?;
            Ok(pattern
                .GetVisibleRanges()?
                .GetElement(0)?
                .GetText(-1)?
                .to_string())
        };
        let mut observed = Vec::new();
        for split in [false, true] {
            if split {
                invoke("Split / Unified")?;
            }
            // Reset through the public scrollbar, not a private navigation hook.
            let pane = HWND(pane_handle as *mut _);
            SendMessageW(
                pane,
                WM_VSCROLL,
                Some(WPARAM(
                    windows::Win32::UI::WindowsAndMessaging::SB_TOP.0 as usize,
                )),
                None,
            );
            for (command, expected) in [
                ("Next change", "20 + changed twenty"),
                ("Next change", "90 + changed ninety"),
                ("Previous change", "20 - context 20"),
                ("Next change", "90 - context 90"),
                ("Next change", "150 + changed one-fifty"),
            ] {
                invoke(command)?;
                let text = visible()?;
                observed.push(text.contains(expected));
                println!("change-navigation split={split} command={command} expected={expected:?} visible={text:?}");
            }
            observed.push(!button("Next change")?.CurrentIsEnabled()?.as_bool());
            observed.push(button("Previous change")?.CurrentIsEnabled()?.as_bool());
        }
        Ok(observed)
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert_eq!(
        observation?,
        vec![true; 14],
        "native change controls show each exact source change and truthful edge availability"
    );
    Ok(())
}

#[test]
fn captured_unpressed_move_preserves_exact_source_selection() -> Result<()> {
    if isolated_client("captured_unpressed_move_preserves_exact_source_selection") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let previous = unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    };
    assert!(!previous.0.is_null(), "physical pointer geometry setup");
    let _dpi = SelectionDpi(previous);
    let (process, found) = selection_capture("unpressed-move", false)?;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetPhysicalCursorPos, SetPhysicalCursorPos, WindowFromPhysicalPoint, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE,
    };
    let [start, end] = selection_points(found.pane, false)?;
    activate_owned_caption(&process, &found)?;
    let mut previous_cursor = POINT::default();
    unsafe {
        GetPhysicalCursorPos(&mut previous_cursor)?;
    }
    let mut physical_start = POINT {
        x: start.0,
        y: start.1,
    };
    let mut physical_end = POINT { x: end.0, y: end.1 };
    unsafe {
        ClientToScreen(found.pane, &mut physical_start).ok()?;
        ClientToScreen(found.pane, &mut physical_end).ok()?;
        assert_eq!(
            WindowFromPhysicalPoint(physical_start),
            found.pane,
            "owned source start"
        );
        assert_eq!(
            WindowFromPhysicalPoint(physical_end),
            found.pane,
            "owned source end"
        );
        assert_eq!(
            GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000,
            0,
            "physical left button is up"
        );
        SetPhysicalCursorPos(physical_end.x, physical_end.y)?;
    }
    mouse_point(found.pane, WM_LBUTTONDOWN, start, true);
    mouse_point(found.pane, WM_MOUSEMOVE, end, true);
    let before_hover = selected_text(found.pane)?;
    unsafe {
        SetPhysicalCursorPos(physical_start.x, physical_start.y)?;
    }
    mouse_point(found.pane, WM_MOUSEMOVE, start, false);
    let after_hover = selected_text(found.pane)?;
    mouse_point(found.pane, WM_LBUTTONUP, end, false);
    let released = !pointer_ownership(found.pane)?.1;
    unsafe {
        SetPhysicalCursorPos(previous_cursor.x, previous_cursor.y)?;
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    println!(
        "unpressed-move-owned-probe: before={before_hover:?}; after={after_hover:?}; wparam=0; released={released}"
    );
    assert!(released, "gesture releases owned capture");
    assert_eq!(
        before_hover,
        vec![SELECTION_SPAN.to_owned()],
        "pressed movement establishes exact source span"
    );
    assert_eq!(
        after_hover,
        vec![SELECTION_SPAN.to_owned()],
        "unpressed movement preserves exact source selection"
    );
    Ok(())
}

#[test]
fn native_visual_shell_modes_filter_and_selection_are_real() -> Result<()> {
    if isolated_client("native_visual_shell_modes_filter_and_selection_are_real") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let old = (1..=80)
        .map(|line| format!("original source {line}\n"))
        .collect::<String>();
    let new = old.replace("original source 40\n", "changed source 40\n");
    let fixture =
        std::env::temp_dir().join(format!("native-shell-modes-{}.json", std::process::id()));
    std::fs::write(&fixture, json!({"ok":true,"command":"diff","data":[
        {"kind":"file","path":"src/alpha.rs","cl":"shell","oldContent":old,"newContent":new},
        {"kind":"file","path":"tests/beta.rs","cl":"navigation","oldContent":"old beta\n","newContent":"selected beta\n"}
    ]}).to_string()).expect("write owned shell fixture");
    let launched = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove owned shell fixture");
    let (process, found) = launched?;
    let handle = found.frame.0 as usize;
    let observation = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::System::Variant::VARIANT;
        use windows::Win32::UI::Accessibility::*;
        use windows::Win32::UI::Controls::TB_ISBUTTONCHECKED;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let hwnd = HWND(handle as *mut _);
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = automation.ElementFromHandle(hwnd)?;
        let by_name = |name: &str| -> Result<IUIAutomationElement> {
            frame.FindFirst(
                TreeScope_Descendants,
                &automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(name))?,
            )
        };
        let document = || -> Result<String> {
            let pane = frame.FindFirst(
                TreeScope_Descendants,
                &automation.CreatePropertyCondition(
                    UIA_ClassNamePropertyId,
                    &VARIANT::from("SodaNativeDiffPane"),
                )?,
            )?;
            Ok(pane
                .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?
                .DocumentRange()?
                .GetText(-1)?
                .to_string())
        };
        let invoke = |name: &str| -> Result<()> {
            by_name(name)?
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
                .Invoke()
        };
        let compact = pattern.DocumentRange()?.GetText(-1)?.to_string();
        assert!(compact.contains("changed source 40"));
        invoke("All")?;
        let full = document()?;
        assert!(full.contains("original source 1\n"));
        assert!(full.contains("original source 80"));
        assert!(
            full.len() > compact.len(),
            "All must expose real additional source, not just repaint a segment"
        );
        let toolbar = FindWindowExW(Some(hwnd), None, w!("ToolbarWindow32"), None)?;
        assert_eq!(
            SendMessageW(toolbar, TB_ISBUTTONCHECKED, Some(WPARAM(63)), None).0,
            1
        );
        let pane = frame.FindFirst(
            TreeScope_Descendants,
            &automation.CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &VARIANT::from("SodaNativeDiffPane"),
            )?,
        )?;
        let scroll = pane.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)?;
        scroll.SetScrollPercent(UIA_ScrollPatternNoScroll, 100.0)?;
        let position = scroll.CurrentVerticalScrollPercent()?;
        let retained_range = pane
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?
            .DocumentRange()?;
        invoke("Switch to light theme")?;
        assert_eq!(
            retained_range.GetText(-1)?.to_string(),
            full,
            "theme keeps the current source provider and text"
        );
        assert_eq!(
            scroll.CurrentVerticalScrollPercent()?,
            position,
            "theme keeps the measured viewport"
        );
        invoke("Switch to dark theme")?;
        assert_eq!(scroll.CurrentVerticalScrollPercent()?, position);
        invoke("Changes")?;
        assert_eq!(document()?, compact);
        assert_eq!(
            SendMessageW(toolbar, TB_ISBUTTONCHECKED, Some(WPARAM(62)), None).0,
            1
        );
        invoke("Split")?;
        let split = document()?;
        assert!(split.len() > compact.len());
        invoke("Unified")?;
        assert_eq!(document()?, compact);
        PostMessageW(
            Some(hwnd),
            WM_SYSCOMMAND,
            WPARAM(SC_KEYMENU as usize),
            LPARAM('n' as isize),
        )?;
        let mut viewer_pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut viewer_pid));
        let menu_item = until(|| {
            let mut after = None;
            while let Ok(popup) = FindWindowExW(None, after, w!("#32768"), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(popup, Some(&mut pid));
                if pid == viewer_pid {
                    let menu = automation.ElementFromHandle(popup).ok()?;
                    let condition = automation
                        .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("Next file"))
                        .ok()?;
                    return menu.FindFirst(TreeScope_Descendants, &condition).ok();
                }
                after = Some(popup);
            }
            None
        })
        .expect("receipt-owned Navigate popup exposes its native menu items to UIA");
        menu_item
            .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)?
            .Invoke()?;
        assert!(
            document()?.contains("selected beta"),
            "actual accessible menu activation changes the source"
        );
        invoke("Previous file")?;
        assert_eq!(document()?, compact);
        let search = GetDlgItem(Some(hwnd), 60)?;
        for character in "beta".encode_utf16() {
            SendMessageW(
                search,
                WM_CHAR,
                Some(WPARAM(character as usize)),
                Some(LPARAM(1)),
            );
        }
        let tree = FindWindowExW(Some(hwnd), None, w!("SysTreeView32"), None)?;
        assert_eq!(
            SendMessageW(tree, windows::Win32::UI::Controls::TVM_GETCOUNT, None, None).0,
            3,
            "real search input filters the hierarchy"
        );
        let beta = by_name("beta.rs")?;
        beta.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)?
            .Select()?;
        let selected = document()?;
        assert!(selected.contains("selected beta"));
        invoke("Split")?;
        let selected_split = document()?;
        invoke("Switch to light theme")?;
        assert_eq!(document()?, selected_split);
        assert_eq!(
            SendMessageW(toolbar, TB_ISBUTTONCHECKED, Some(WPARAM(65)), None).0,
            1
        );
        assert_eq!(
            SendMessageW(tree, windows::Win32::UI::Controls::TVM_GETCOUNT, None, None).0,
            3
        );
        invoke("Switch to dark theme")?;
        for _ in "beta".chars() {
            SendMessageW(search, WM_CHAR, Some(WPARAM(8)), Some(LPARAM(1)));
        }
        assert_eq!(
            SendMessageW(tree, windows::Win32::UI::Controls::TVM_GETCOUNT, None, None).0,
            6,
            "clearing input restores the actual inventory"
        );
        invoke("Unified")?;
        assert_eq!(
            document()?,
            selected,
            "clearing search retains the real selected source"
        );
        Ok((compact.len(), full.len(), split.len(), selected))
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    println!("native-shell-mode-proof:{:?}", observation?);
    Ok(())
}

#[test]
fn native_visual_shell_duplicate_paths_select_their_own_content() -> Result<()> {
    if isolated_client("native_visual_shell_duplicate_paths_select_their_own_content") {
        return Ok(());
    }
    let _desktop = ActiveDesktop::reserve()?;
    let fixture =
        std::env::temp_dir().join(format!("native-shell-identity-{}.json", std::process::id()));
    std::fs::write(&fixture, json!({"ok":true,"command":"diff","data":[
        {"kind":"file","path":"src/shared.rs","cl":"first","oldContent":"old first\n","newContent":"first body\n"},
        {"kind":"file","path":"src/shared.rs","cl":"second","oldContent":"old second\n","newContent":"second body\n"}
    ]}).to_string()).expect("write owned duplicate-path fixture");
    let launched = launch_capture(&fixture);
    std::fs::remove_file(&fixture).expect("remove owned duplicate-path fixture");
    let (process, found) = launched?;
    let handle = found.frame.0 as usize;
    let observation = query_pattern(found.pane, move |pattern| unsafe {
        use windows::Win32::System::Variant::VARIANT;
        use windows::Win32::UI::Accessibility::*;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        let frame = automation.ElementFromHandle(HWND(handle as *mut _))?;
        assert!(pattern
            .DocumentRange()?
            .GetText(-1)?
            .to_string()
            .contains("first body"));
        let group = frame.FindFirst(
            TreeScope_Descendants,
            &automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("second"))?,
        )?;
        let leaf = group.FindFirst(
            TreeScope_Descendants,
            &automation.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("shared.rs"))?,
        )?;
        leaf.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)?
            .Select()?;
        let pane = frame.FindFirst(
            TreeScope_Descendants,
            &automation.CreatePropertyCondition(
                UIA_ClassNamePropertyId,
                &VARIANT::from("SodaNativeDiffPane"),
            )?,
        )?;
        let selected = pane
            .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)?
            .DocumentRange()?
            .GetText(-1)?
            .to_string();
        assert!(
            selected.contains("second body"),
            "the second changelist leaf must present its own source, got {selected:?}"
        );
        Ok(selected)
    });
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    println!("native-shell-identity-proof:{:?}", observation?);
    Ok(())
}

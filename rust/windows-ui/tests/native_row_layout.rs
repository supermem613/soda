#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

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
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::BitBlt;
use windows::Win32::Graphics::Gdi::CreateCompatibleBitmap;
use windows::Win32::Graphics::Gdi::CreateCompatibleDC;
use windows::Win32::Graphics::Gdi::DeleteDC;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Graphics::Gdi::GetDC;
use windows::Win32::Graphics::Gdi::GetDIBits;
use windows::Win32::Graphics::Gdi::ReleaseDC;
use windows::Win32::Graphics::Gdi::SelectObject;
use windows::Win32::Graphics::Gdi::UpdateWindow;
use windows::Win32::Graphics::Gdi::BITMAPINFO;
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::Graphics::Gdi::BI_RGB;
use windows::Win32::Graphics::Gdi::DIB_RGB_COLORS;
use windows::Win32::Graphics::Gdi::SRCCOPY;
use windows::Win32::Graphics::Gdi::*;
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
use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
use windows::Win32::UI::WindowsAndMessaging::WM_CLOSE;
use windows::Win32::UI::WindowsAndMessaging::WM_COMMAND;
use windows::Win32::UI::WindowsAndMessaging::WM_DPICHANGED;
use windows::Win32::UI::WindowsAndMessaging::{
    GetScrollInfo, SystemParametersInfoW, SB_BOTTOM, SB_TOP, SB_VERT, SCROLLINFO, SIF_ALL,
    SPI_GETWHEELSCROLLLINES, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WHEEL_DELTA, WM_KEYDOWN,
    WM_MOUSEWHEEL, WM_VSCROLL,
};
/// Left ink starts at x=1, not x=0. Eight pixels covers that inset and antialiasing.
/// The observed miss is more than 100px, so this bound still fails the current drawing.
const COLUMN_ORIGIN_TOLERANCE_PX: i32 = 8;
/// Initial shell admission measured under 0.8s. Reuse the launcher ten-second watchdog.
const ADMISSION_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, PartialEq, Eq)]
struct Band {
    y0: i32,
    y1: i32,
    x0: i32,
    x1: i32,
}

struct Capture {
    width: i32,
    height: i32,
    bands: Vec<Band>,
}

struct OwnedViewer(HANDLE);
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
    }
}

struct Found {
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

fn capture(pane: HWND) -> Capture {
    capture_at_dpi(pane, unsafe { GetDpiForWindow(pane) })
}

fn capture_at_dpi(pane: HWND, dpi: u32) -> Capture {
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(!previous.0.is_null(), "physical screenshot coordinates");
    let _thread_dpi = ThreadDpi(previous);
    unsafe {
        RedrawWindow(
            Some(pane),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        )
        .ok()
        .expect("native row-layout pane update");
        DwmFlush().expect("native row-layout DWM flush");

        let mut rect = RECT::default();
        if GetClientRect(pane, &mut rect).is_err() || rect.right <= 0 || rect.bottom <= 0 {
            return Capture {
                width: 0,
                height: 0,
                bands: Vec::new(),
            };
        }
        let width = rect.right;
        let height = rect.bottom;
        let mut window = RECT::default();
        if GetWindowRect(pane, &mut window).is_err() {
            return Capture {
                width,
                height,
                bands: Vec::new(),
            };
        }
        let desktop = GetDC(None);
        let memory = CreateCompatibleDC(Some(desktop));
        let bitmap = CreateCompatibleBitmap(desktop, width, height);
        if desktop.is_invalid() || memory.is_invalid() || bitmap.is_invalid() {
            if !desktop.is_invalid() {
                ReleaseDC(None, desktop);
            }
            if !memory.is_invalid() {
                let _ = DeleteDC(memory);
            }
            return Capture {
                width,
                height,
                bands: Vec::new(),
            };
        }
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(desktop),
            window.left,
            window.top,
            SRCCOPY,
        );
        SelectObject(memory, previous);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(raw.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, desktop);
        if copied.is_err() || lines <= 0 {
            return Capture {
                width,
                height,
                bands: Vec::new(),
            };
        }
        let mut histogram = vec![0usize; 4096];
        for y in (0..height).step_by(4) {
            let row = &raw[(y as usize) * (width as usize) * 4..];
            for x in (0..width).step_by(4) {
                let pixel = &row[(x as usize) * 4..];
                let key = (((pixel[2] >> 4) as usize) << 8)
                    | (((pixel[1] >> 4) as usize) << 4)
                    | ((pixel[0] >> 4) as usize);
                histogram[key] += 1;
            }
        }
        let dominant = histogram
            .iter()
            .enumerate()
            .max_by_key(|(_, count)| **count)
            .map(|(key, _)| key)
            .unwrap_or(0);
        let background = [
            ((dominant & 0xf) * 16 + 8) as i16,
            (((dominant >> 4) & 0xf) * 16 + 8) as i16,
            (((dominant >> 8) & 0xf) * 16 + 8) as i16,
        ];
        let mut bands: Vec<Band> = Vec::new();
        for y in 0..height {
            let row = &raw[(y as usize) * (width as usize) * 4..];
            let mut xs = Vec::new();
            // The approved unified layout has a 31-DIP overview, two 47-DIP
            // number gutters, a 22-DIP sign column and 14-DIP text padding.
            // Full-height change edges in those gutters are not source ink.
            let source_left = ((31 + 47 + 47 + 22 + 14) * dpi + 48) / 96;
            for x in 0..width {
                if x < source_left as i32 || x >= width - 20 {
                    continue;
                }
                let pixel = &row[(x as usize) * 4..];
                let difference = (0..3)
                    .map(|channel| (pixel[channel] as i16 - background[channel] as i16).abs())
                    .max()
                    .unwrap_or(0);
                let foreground = pixel[0].max(pixel[1]).max(pixel[2]) as i16;
                if difference > 24 && foreground >= 96 {
                    xs.push(x);
                }
            }
            if xs.is_empty() {
                continue;
            }
            let x0 = *xs.first().expect("ink x");
            let x1 = *xs.last().expect("ink x");
            if let Some(band) = bands.last_mut() {
                if y <= band.y1 + 2 {
                    band.y1 = y;
                    band.x0 = band.x0.min(x0);
                    band.x1 = band.x1.max(x1);
                    continue;
                }
            }
            bands.push(Band {
                y0: y,
                y1: y,
                x0,
                x1,
            });
        }
        Capture {
            width,
            height,
            bands,
        }
    }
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
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let rust = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Rust workspace");
    let executable = rust.join("target").join("debug").join("sd.exe");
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
    let process =
        OwnedViewer(unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)? });
    let found = until(|| find_viewer(pid)).expect("native diff pane");
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::WM_NULL;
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
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let fixture = std::env::temp_dir().join(format!("soda-scroll-{}.json", std::process::id()));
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
    std::fs::remove_file(&fixture).expect("remove consumed scroll capture");
    let top = until(|| {
        let shot = capture(found.pane);
        (!shot.bands.is_empty()).then_some(shot)
    })
    .expect("initial row ink");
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
        let _ = GetScrollInfo(found.pane, SB_VERT, &mut bottom);
    }
    let bottom_ink = capture(found.pane);
    unsafe {
        SendMessageW(
            found.pane,
            WM_VSCROLL,
            Some(WPARAM(SB_TOP.0 as usize)),
            None,
        );
        let _ = UpdateWindow(found.pane);
    }
    let restored = capture(found.pane);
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
    let short_ink = until(|| {
        let shot = capture(found.pane);
        unsafe {
            GetScrollInfo(found.pane, SB_VERT, &mut short_file).expect("selected file scrollbar");
        }
        (short_file.nPos == 0 && short_file.nMax < short_file.nPage as i32 && shot.bands.len() == 1)
            .then_some(shot)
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
            && bottom_ink.bands != top.bands
            && restored.bands == top.bands,
        "rows must reach the scrollbar bottom, draw that page, and restore the top; \
         range {} page {} top {} bottom {}; changed ink {}; restored ink {}",
        bottom.nMax,
        bottom.nPage,
        initial.nPos,
        bottom.nPos,
        bottom_ink.bands != top.bands,
        restored.bands == top.bands
    );
    assert!(
        short_file.nPos == 0
            && short_file.nMax < short_file.nPage as i32
            && short_ink.bands.len() == 1,
        "selecting the short file must draw its first row with a reset viewport; \
         range {} page {} position {} bands {}",
        short_file.nMax,
        short_file.nPage,
        short_file.nPos,
        short_ink.bands.len()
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
    let before = until(|| {
        let shot = capture(found.pane);
        (shot.bands.len() == 4).then_some(shot)
    })
    .expect("four baseline source rows");
    let dpi = unsafe { GetDpiForWindow(found.frame) };
    // Twice the current DPI is a message input, not an application limit.
    // This isolates rendering response from a real monitor transition.
    let requested = dpi * 2;
    let span = before.bands[3].y0 - before.bands[0].y0;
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
    let scaled = |shot: &Capture| {
        if shot.bands.len() < 4 {
            return false;
        }
        let source_bands = &shot.bands[..4];
        let observed = source_bands[3].y0 - source_bands[0].y0;
        // Each span has two integer raster boundaries. Allow their pixel quantization.
        (i64::from(observed) * i64::from(dpi) - i64::from(span) * i64::from(requested)).abs()
            <= 2 * i64::from(dpi + requested)
    };
    let after = until(|| {
        let shot = capture_at_dpi(found.pane, requested);
        scaled(&shot).then_some(shot)
    })
    .unwrap_or_else(|| capture_at_dpi(found.pane, requested));
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(WaitForSingleObject(process.0, 10_000), WAIT_OBJECT_0);
    }
    assert!(
        scaled(&after),
        "WM_DPICHANGED must scale source-row pitch by its supplied DPI: initial {dpi}, requested {requested}, initial span {span}, resulting origins {:?}",
        after.bands.iter().map(|band| band.y0).collect::<Vec<_>>()
    );
    Ok(())
}

#[test]
fn captured_rows_occupy_one_line_and_split_at_half_width() -> Result<()> {
    let _desktop = test_resource::ActiveDesktop::reserve()?;
    let (process, found) = launch()?;
    let unified = until(|| {
        let shot = capture(found.pane);
        (shot.bands.len() == 4).then_some(shot)
    })
    .unwrap_or_else(|| capture(found.pane));
    unsafe {
        SendMessageW(found.frame, WM_COMMAND, Some(WPARAM(1)), Some(LPARAM(0)));
        let _ = UpdateWindow(found.pane);
    }
    let split = until(|| {
        let shot = capture(found.pane);
        (shot.bands != unified.bands && !shot.bands.is_empty()).then_some(shot)
    })
    .unwrap_or_else(|| capture(found.pane));
    let dpi = unsafe { GetDpiForWindow(found.frame) };
    unsafe {
        PostMessageW(Some(found.frame), WM_CLOSE, WPARAM(0), LPARAM(0))?;
        assert_eq!(
            WaitForSingleObject(process.0, 10_000),
            WAIT_OBJECT_0,
            "native viewer must finish after close"
        );
    }
    let mut failures = Vec::new();
    if unified.bands.len() != 4 {
        failures.push(format!(
            "expected 4 source-row ink bands, saw {} at dpi {dpi} pane {}x{}",
            unified.bands.len(),
            unified.width,
            unified.height
        ));
    } else {
        let expected = 3.0 * 21.0 * f64::from(dpi) / 96.0;
        let observed = unified.bands[3].y0 - unified.bands[0].y0;
        let heights: Vec<_> = unified
            .bands
            .iter()
            .map(|band| band.y1 - band.y0 + 1)
            .collect();
        // The approved pitch is 21 DIPs, not a multiple of lowercase glyph ink.
        // Account for this fixture's measured glyph heights and two raster boundaries.
        let tolerance = heights.iter().max().unwrap() - heights.iter().min().unwrap() + 2;
        if (f64::from(observed) - expected).abs() > f64::from(tolerance) {
            failures.push(format!(
                "source rows must use the approved 21-DIP pitch: expected span {expected}px, observed {observed}px at dpi {dpi}, measured glyph heights {heights:?}"
            ));
        }
    }
    if split.bands == unified.bands || split.bands.is_empty() {
        failures.push("split command did not change pane ink".to_owned());
    } else {
        let half = split.width / 2;
        let right_ink = split
            .bands
            .iter()
            .any(|band| band.x1 > half && band.x1 - half > COLUMN_ORIGIN_TOLERANCE_PX);
        if !right_ink {
            failures.push(format!(
                "split command must draw source ink in the right half; half {half}px pane {}px dpi {dpi}",
                split.width
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    Ok(())
}

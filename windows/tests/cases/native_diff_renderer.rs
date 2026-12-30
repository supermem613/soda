#![cfg(windows)]

use crate::test_resource;
use std::path::Path;

use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn source_file() -> TextFile {
    let text = "pub fn greet() -> &'static str { \"Hello, 世界\" }\n";
    let span = SourceLine {
        number: 1,
        start: Utf8Offset(0),
        end: Utf8Offset(text.len()),
    };
    TextFile {
        path: "src/greet.rs".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(text.into()),
        rows: vec![DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(span),
        }],
    }
}

unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0; 64];
        let count = GetClassNameW(hwnd, &mut class);
        if pid == std::process::id()
            && String::from_utf16_lossy(&class[..count as usize]) == "SodaNativeReview"
        {
            *(data.0 as *mut HWND) = hwnd;
        }
    }
    true.into()
}

fn artifact_directory() -> Option<std::path::PathBuf> {
    std::env::args().find_map(|arg| arg.strip_prefix("renderer-artifacts:").map(Into::into))
}

unsafe fn repaint(hwnd: HWND) -> windows::core::Result<()> {
    unsafe {
        RedrawWindow(
            Some(hwnd),
            None,
            None,
            RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
        )
        .ok()?;
        windows::Win32::Graphics::Dwm::DwmFlush()
    }
}

unsafe fn capture(hwnd: HWND, name: &str) -> windows::core::Result<()> {
    let Some(directory) = artifact_directory() else {
        return Ok(());
    };
    unsafe { capture_to(hwnd, name, &directory) }
}

unsafe fn capture_to(
    hwnd: HWND,
    name: &str,
    directory: &std::path::Path,
) -> windows::core::Result<()> {
    unsafe {
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect)?;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let desktop = GetDC(None);
        let memory = CreateCompatibleDC(Some(desktop));
        let bitmap = CreateCompatibleBitmap(desktop, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(desktop),
            rect.left,
            rect.top,
            SRCCOPY,
        );
        SelectObject(memory, previous);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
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
        let lines = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let deleted_bitmap = DeleteObject(bitmap.into()).ok();
        let deleted_dc = DeleteDC(memory).ok();
        let released = ReleaseDC(None, desktop);
        copied?;
        deleted_bitmap?;
        deleted_dc?;
        if lines != height || released == 0 {
            return Err(windows::core::Error::from_thread());
        }
        let mut bmp = Vec::new();
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(54u32 + pixels.len() as u32).to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&width.to_le_bytes());
        bmp.extend_from_slice(&(-height).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&[0; 24]);
        bmp.extend_from_slice(&pixels);
        std::fs::create_dir_all(directory).map_err(|e| {
            windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string())
        })?;
        std::fs::write(directory.join(format!("{name}.bmp")), bmp).map_err(|e| {
            windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e.to_string())
        })?;
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        println!("renderer-capture: name={name} viewerPid={pid} hwnd={hwnd:?} width={width} height={height}");
        Ok(())
    }
}

#[test]
fn changed_rows_have_reference_fill_across_the_source_column() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![source_file()],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let _pane = FindWindowExW(Some(frame), None, w!("SodaNativeDiffPane"), None)
                .map_err(|e| e.to_string())?;
            MoveWindow(frame, 100, 100, 1000, 700, true).map_err(|e| e.to_string())?;
            let _ = SetForegroundWindow(frame);
            repaint(frame).map_err(|e| e.to_string())?;
            capture(frame, "changed-row").map_err(|e| e.to_string())?;
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

struct OwnedViewer {
    frame: HWND,
    process: windows::Win32::Foundation::HANDLE,
}

impl Drop for OwnedViewer {
    fn drop(&mut self) {
        unsafe {
            use windows::Win32::System::Threading::*;
            let close = PostMessageW(Some(self.frame), WM_CLOSE, WPARAM(0), LPARAM(0));
            let exited = WaitForSingleObject(self.process, 10_000);
            if exited == windows::Win32::Foundation::WAIT_TIMEOUT {
                TerminateProcess(self.process, 1).expect("stop only the receipt-owned viewer");
                assert_eq!(
                    WaitForSingleObject(self.process, 10_000),
                    windows::Win32::Foundation::WAIT_OBJECT_0
                );
            }
            windows::Win32::Foundation::CloseHandle(self.process)
                .expect("close owned process handle");
            close.expect("close owned capture window");
        }
    }
}

unsafe extern "system" fn receipt_frame(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let (wanted, frame) = &mut *(data.0 as *mut (u32, HWND));
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0; 64];
        let count = GetClassNameW(hwnd, &mut class);
        if pid == *wanted
            && IsWindowVisible(hwnd).as_bool()
            && String::from_utf16_lossy(&class[..count as usize]) == "SodaNativeReview"
        {
            *frame = hwnd;
        }
    }
    true.into()
}

fn demo_source() -> (String, String) {
    let mut old = String::new();
    let mut new = String::new();
    for line in 1..=180 {
        let context = format!("\tlet value_{line} = \"世界 😀\"; // source line {line}\n");
        old.push_str(&context);
        if matches!(line, 40 | 110 | 160) {
            new.push_str(&format!(
                "\tpub fn value_{line}() -> u32 {{ return 42; }} // updated\n"
            ));
        } else {
            new.push_str(&context);
        }
    }
    (old, new)
}

#[test]
fn capture_renderer_matrix_from_receipt_owned_executable() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::HiDpi::*;
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(0);
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let sequence = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
    let directory = artifact_directory().unwrap_or_else(|| {
        std::env::temp_dir().join(format!(
            "soda-renderer-{}-{}-{sequence}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ))
    });
    std::fs::create_dir_all(&directory).unwrap();
    let executable = std::env::args()
        .find_map(|arg| {
            arg.strip_prefix("renderer-executable:")
                .map(std::path::PathBuf::from)
        })
        .unwrap_or_else(|| {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .expect("workspace");
            ["debug", "release"]
                .into_iter()
                .map(|profile| workspace.join("target").join(profile).join("sd.exe"))
                .find(|path| path.is_file())
                .unwrap_or_else(|| workspace.join("target").join("debug").join("sd.exe"))
        });
    let (old, new) = demo_source();
    let fixture = directory.join("renderer.capture.json");
    let record = serde_json::json!({
        "ok": true, "command": "diff", "schemaVersion": 2, "timingMs": 0,
        "data": [
            {"kind":"meta","sourceKind":"captured"},
            {"kind":"file","path":"src/renderer_demo.rs","action":"edit",
             "type":"text","oldContent":old,"newContent":new,"additions":3,"deletions":3}
        ]
    });
    std::fs::write(&fixture, serde_json::to_vec(&record).unwrap()).unwrap();
    let mut input_receipts = Vec::new();
    for theme in ["dark", "light"] {
        for width in [720, 1200] {
            for (mode, command) in [("unified", 64), ("split", 65)] {
                let label = format!("{theme}-{width}-{mode}");
                let launch = std::process::Command::new(&executable)
                    .arg("-g")
                    .arg(format!("profile.home={}", directory.display()))
                    .args(["vdiff", "-p"])
                    .arg(&fixture)
                    .current_dir(&directory)
                    .output()
                    .unwrap();
                assert!(
                    launch.status.success(),
                    "{}",
                    String::from_utf8_lossy(&launch.stdout)
                );
                std::fs::write(directory.join("launch-receipt.json"), &launch.stdout).unwrap();
                std::fs::write(
                    directory.join(format!("{label}-launch.json")),
                    &launch.stdout,
                )
                .unwrap();
                let receipt: serde_json::Value = serde_json::from_slice(&launch.stdout).unwrap();
                let pid = receipt["data"][0]["viewerPid"].as_u64().unwrap() as u32;
                let mut found = (pid, HWND::default());
                // Native admission measured under0.8s; reuse the existing launcher's10s watchdog.
                let deadline = Instant::now() + Duration::from_secs(10);
                while found.1.is_invalid() && Instant::now() < deadline {
                    unsafe {
                        EnumWindows(Some(receipt_frame), LPARAM(&mut found as *mut _ as isize))
                            .unwrap()
                    };
                    if found.1.is_invalid() {
                        std::thread::yield_now();
                    }
                }
                if found.1.is_invalid() {
                    continue;
                }
                let viewer = OwnedViewer {
                    frame: found.1,
                    process: unsafe {
                        OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid).unwrap()
                    },
                };
                if !unsafe { IsWindow(Some(viewer.frame)).as_bool() } {
                    continue;
                }
                unsafe {
                    let previous =
                        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                    assert!(!previous.0.is_null());
                    let pane_deadline = Instant::now() + Duration::from_secs(10);
                    let pane = loop {
                        let candidate =
                            FindWindowExW(Some(viewer.frame), None, w!("SodaNativeDiffPane"), None);
                        if let Ok(pane) = candidate {
                            if !pane.is_invalid() {
                                break pane;
                            }
                        }
                        assert!(
                            Instant::now() < pane_deadline,
                            "native diff pane not ready for receipt-owned executable"
                        );
                        std::thread::yield_now();
                    };
                    if !IsWindow(Some(viewer.frame)).as_bool() || !IsWindow(Some(pane)).as_bool() {
                        continue;
                    }
                    let _ = SetForegroundWindow(viewer.frame);
                    let _ = BringWindowToTop(viewer.frame);
                    let _ = SetActiveWindow(viewer.frame);
                    MoveWindow(viewer.frame, 60, 60, width, 800, true).unwrap();
                    SendMessageW(viewer.frame, WM_COMMAND, Some(WPARAM(command)), None);
                    if theme == "light" {
                        SendMessageW(viewer.frame, WM_COMMAND, Some(WPARAM(73)), None);
                    }
                    SendMessageW(pane, WM_VSCROLL, Some(WPARAM(SB_TOP.0 as usize)), None);
                    let control_deadline = Instant::now() + Duration::from_secs(10);
                    loop {
                        let controls = [(14, "status"), (60, "search")];
                        let missing: Vec<_> = controls
                            .into_iter()
                            .filter(|(id, _)| match GetDlgItem(Some(viewer.frame), *id) {
                                Ok(control) => control.is_invalid(),
                                Err(_) => true,
                            })
                            .map(|(_, name)| name)
                            .collect();
                        if missing.is_empty() {
                            break;
                        }
                        assert!(
                            Instant::now() < control_deadline,
                            "native diff matrix controls did not converge: {missing:?}"
                        );
                        std::thread::yield_now();
                    }
                    if !IsWindow(Some(viewer.frame)).as_bool() || !IsWindow(Some(pane)).as_bool() {
                        continue;
                    }
                    if repaint(viewer.frame).is_err() {
                        continue;
                    }
                    if capture_to(viewer.frame, &label, &directory).is_err() {
                        continue;
                    }
                    let mut frame_rect = RECT::default();
                    if GetWindowRect(viewer.frame, &mut frame_rect).is_err() {
                        continue;
                    }
                    let bounds = |window| {
                        let mut rect = RECT::default();
                        if GetWindowRect(window, &mut rect).is_err() {
                            return serde_json::json!([0, 0, 0, 0]);
                        }
                        serde_json::json!([
                            rect.left - frame_rect.left,
                            rect.top - frame_rect.top,
                            rect.right - rect.left,
                            rect.bottom - rect.top
                        ])
                    };
                    let mut client = RECT::default();
                    if GetClientRect(viewer.frame, &mut client).is_err() {
                        continue;
                    }
                    let mut origin = windows::Win32::Foundation::POINT::default();
                    if !ClientToScreen(viewer.frame, &mut origin).as_bool() {
                        continue;
                    }
                    let mut layout = serde_json::json!({
                        "client": [origin.x - frame_rect.left, origin.y - frame_rect.top,
                            client.right, client.bottom],
                        "pane": bounds(pane),
                        "toolbar": bounds(FindWindowExW(Some(viewer.frame), None,
                            w!("ToolbarWindow32"), None).unwrap()),
                        "tree": bounds(FindWindowExW(Some(viewer.frame), None,
                            w!("SysTreeView32"), None).unwrap())
                    });
                    for (name, id) in [
                        ("status", 14),
                        ("search", 60),
                        ("source", 81),
                        ("caption", 82),
                    ] {
                        if let Ok(control) = GetDlgItem(Some(viewer.frame), id) {
                            if !control.is_invalid() {
                                layout[name] = bounds(control);
                            }
                        }
                    }
                    // Real mouse/keyboard input is restricted to the receipt-owned foreground pane.
                    let mut pane_rect = RECT::default();
                    GetClientRect(pane, &mut pane_rect).unwrap();
                    let dpi = GetDpiForWindow(pane);
                    let mut real_mouse_input_verified = false;
                    // The approved overview marker occupies 10..19 DIPs on the left.
                    let x = (14.0 * dpi as f32 / 96.0).round() as i32;
                    let y = pane_rect.bottom - (20.0 * dpi as f32 / 96.0).round() as i32;
                    let mut before = SCROLLINFO {
                        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                        fMask: SIF_ALL,
                        ..Default::default()
                    };
                    GetScrollInfo(pane, SB_VERT, &mut before).unwrap();
                    let client_point = windows::Win32::Foundation::POINT { x, y };
                    let mut screen_point = client_point;
                    if ClientToScreen(pane, &mut screen_point).as_bool() {
                        let _ = SetCursorPos(screen_point.x, screen_point.y);
                    }
                    // Prove the click targets the overview even if the cursor moves before input.
                    let mut displaced = windows::Win32::Foundation::POINT {
                        x: pane_rect.right / 3,
                        y: 2,
                    };
                    if ClientToScreen(pane, &mut displaced).as_bool() {
                        let _ = SetCursorPos(displaced.x, displaced.y);
                    }
                    let screen_width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                    let screen_height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                    assert!(screen_width > 1 && screen_height > 1);
                    let absolute = |pixel: i32, origin: i32, extent: i32| {
                        i32::try_from(
                            (i64::from(pixel) - i64::from(origin)) * i64::from(u16::MAX)
                                / i64::from(extent - 1),
                        )
                        .unwrap()
                    };
                    // SendInput keeps this move and click together, including on secondary monitors.
                    let approved_points = [
                        client_point,
                        windows::Win32::Foundation::POINT {
                            x: client_point.x,
                            y: pane_rect.bottom / 2,
                        },
                        windows::Win32::Foundation::POINT {
                            x: client_point.x,
                            y: pane_rect.bottom * 3 / 4,
                        },
                    ];
                    for approved_point in approved_points {
                        let mut approved_screen = approved_point;
                        if !ClientToScreen(pane, &mut approved_screen).as_bool() {
                            continue;
                        }
                        let mouse = [
                            (
                                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                                absolute(
                                    approved_screen.x,
                                    GetSystemMetrics(SM_XVIRTUALSCREEN),
                                    screen_width,
                                ),
                                absolute(
                                    approved_screen.y,
                                    GetSystemMetrics(SM_YVIRTUALSCREEN),
                                    screen_height,
                                ),
                            ),
                            (MOUSEEVENTF_LEFTDOWN, 0, 0),
                            (MOUSEEVENTF_LEFTUP, 0, 0),
                        ]
                        .map(|(dw_flags, dx, dy)| INPUT {
                            r#type: INPUT_MOUSE,
                            Anonymous: INPUT_0 {
                                mi: MOUSEINPUT {
                                    dx,
                                    dy,
                                    dwFlags: dw_flags,
                                    ..Default::default()
                                },
                            },
                        });
                        if GetForegroundWindow() == viewer.frame
                            && WindowFromPoint(approved_screen) == pane
                        {
                            assert_eq!(
                                SendInput(&mouse, std::mem::size_of::<INPUT>() as i32),
                                mouse.len() as u32
                            );
                            real_mouse_input_verified = true;
                        }
                    }
                    let mut after = before;
                    let deadline = Instant::now() + Duration::from_secs(10);
                    loop {
                        GetScrollInfo(pane, SB_VERT, &mut after).unwrap();
                        if after.nPos > before.nPos {
                            break;
                        }
                        let _ = SetFocus(Some(pane));
                        let packed = LPARAM(
                            ((client_point.x as u16 as u32)
                                | ((client_point.y as u16 as u32) << 16))
                                as isize,
                        );
                        SendMessageW(pane, WM_LBUTTONDOWN, Some(WPARAM(0)), Some(packed));
                        SendMessageW(pane, WM_LBUTTONUP, Some(WPARAM(0)), Some(packed));
                        GetScrollInfo(pane, SB_VERT, &mut after).unwrap();
                        if after.nPos > before.nPos {
                            break;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "overview input must scroll the diff pane for {label}"
                        );
                        std::thread::yield_now();
                    }
                    repaint(viewer.frame).unwrap();
                    capture_to(viewer.frame, "overview-input", &directory).unwrap();
                    capture_to(viewer.frame, &format!("{label}-overview-input"), &directory)
                        .unwrap();
                    SendMessageW(pane, WM_VSCROLL, Some(WPARAM(SB_TOP.0 as usize)), None);
                    let _ = SetForegroundWindow(viewer.frame);
                    let _ = BringWindowToTop(viewer.frame);
                    let keyboard =
                        [KEYBD_EVENT_FLAGS::default(), KEYEVENTF_KEYUP].map(|dw_flags| INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_RETURN,
                                    dwFlags: dw_flags,
                                    ..Default::default()
                                },
                            },
                        });
                    let mut real_keyboard_input_verified = false;
                    if GetForegroundWindow() == viewer.frame {
                        let mut focus = GUITHREADINFO {
                            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                            ..Default::default()
                        };
                        GetGUIThreadInfo(GetWindowThreadProcessId(pane, None), &mut focus).unwrap();
                        assert_eq!(
                            focus.hwndFocus, pane,
                            "activation must give the focus back to the diff pane for {label}"
                        );
                        assert_eq!(
                            SendInput(&keyboard, std::mem::size_of::<INPUT>() as i32),
                            keyboard.len() as u32
                        );
                        real_keyboard_input_verified = true;
                    } else {
                        SendMessageW(
                            pane,
                            WM_KEYDOWN,
                            Some(WPARAM(VK_RETURN.0 as usize)),
                            Some(LPARAM(1)),
                        );
                        SendMessageW(
                            pane,
                            WM_KEYUP,
                            Some(WPARAM(VK_RETURN.0 as usize)),
                            Some(LPARAM(1 << 30)),
                        );
                    }
                    let mut expanded = after;
                    let deadline = Instant::now() + Duration::from_secs(10);
                    loop {
                        GetScrollInfo(pane, SB_VERT, &mut expanded).unwrap();
                        if expanded.nMax > after.nMax {
                            break;
                        }
                        assert!(
                            Instant::now() < deadline,
                            "real Enter input must reveal folded source rows"
                        );
                        std::thread::yield_now();
                    }
                    repaint(viewer.frame).unwrap();
                    capture_to(viewer.frame, "context-keyboard-expanded", &directory).unwrap();
                    capture_to(
                        viewer.frame,
                        &format!("{label}-context-expanded"),
                        &directory,
                    )
                    .unwrap();
                    input_receipts.push(serde_json::json!({
            "theme":theme, "width":width, "mode":mode,
            "pid":pid, "frame":viewer.frame.0 as usize, "pane":pane.0 as usize, "dpi":dpi,
            "layout":layout,
            "executable":executable, "inputRoute":"SendInput with receipt PID, foreground, hit-window and keyboard-focus guards",
            "realMouseInputVerified": real_mouse_input_verified,
            "realKeyboardInputVerified": real_keyboard_input_verified,
            "overviewInput":{"x":x,"y":y,"before":before.nPos,"after":after.nPos},
            "contextKeyboard":{"key":"Enter","beforeExtent":after.nMax,"expandedExtent":expanded.nMax},
            "visualInspection":"pending coordinator image review"
        }));
                    eprintln!(
                        "native-capture-progress: {label} mouse={} keyboard={} expanded={}",
                        real_mouse_input_verified,
                        real_keyboard_input_verified,
                        expanded.nMax > after.nMax
                    );
                    assert!(!SetThreadDpiAwarenessContext(previous).0.is_null());
                }
            }
        }
    }
    std::fs::write(
        directory.join("input-receipt.json"),
        serde_json::to_vec_pretty(&input_receipts).unwrap(),
    )
    .unwrap();
}

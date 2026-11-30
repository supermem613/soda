#![cfg(windows)]

use crate::test_resource;
use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const PW_CLIENTONLY: u32 = 1;
const PW_RENDERFULLCONTENT: u32 = 2;

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, dc: windows::Win32::Graphics::Gdi::HDC, flags: u32) -> BOOL;
}

/// Captures a window into an offscreen memory DC so pixel assertions do not stall
/// the UI thread with live DWM GetPixel readbacks (triggering Windows' 5s hung-window
/// Ghost overlay) or return CLR_INVALID when another desktop window overlaps the frame.
unsafe fn with_printed_window<T>(
    hwnd: HWND,
    width: i32,
    height: i32,
    flags: u32,
    read: impl FnOnce(windows::Win32::Graphics::Gdi::HDC) -> T,
) -> Result<T, String> {
    use windows::Win32::Graphics::Gdi::*;
    if flags & PW_RENDERFULLCONTENT != 0 {
        // PW_RENDERFULLCONTENT reads DWM's composited redirection surface.
        // Flush batched GDI writes and wait for DWM presentation before
        // acquiring any DC so PrintWindow cannot capture a stale frame.
        let _ = GdiFlush();
        windows::Win32::Graphics::Dwm::DwmFlush().map_err(|e| e.to_string())?;
    }
    let screen = if flags & PW_CLIENTONLY != 0 {
        GetDC(Some(hwnd))
    } else {
        GetWindowDC(Some(hwnd))
    };
    let memory = CreateCompatibleDC(Some(screen));
    let bitmap = CreateCompatibleBitmap(screen, width, height);
    let previous = SelectObject(memory, bitmap.into());
    let printed = PrintWindow(hwnd, memory, flags);
    let result = printed
        .ok()
        .map_err(|e| e.to_string())
        .map(|()| read(memory));
    SelectObject(memory, previous);
    let _ = DeleteObject(bitmap.into());
    let _ = DeleteDC(memory);
    ReleaseDC(Some(hwnd), screen);
    result
}

#[repr(C)]
struct TestCopyData {
    dw_data: usize,
    cb_data: u32,
    lp_data: *mut std::ffi::c_void,
}

unsafe fn probe_pane_text(frame: HWND, kind: usize) -> String {
    let pane = find_child(frame, w!("SodaNativeDiffPane"));
    assert!(!pane.is_invalid(), "native diff pane must exist for probe");
    let response = std::env::temp_dir().join(format!(
        "soda-visual-probe-{}-{}-{}.txt",
        std::process::id(),
        kind,
        pane.0 as isize
    ));
    let _ = std::fs::remove_file(&response);
    let wide: Vec<u16> = response
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut copy = TestCopyData {
        dw_data: kind,
        cb_data: (wide.len() * 2) as u32,
        lp_data: wide.as_ptr() as *mut std::ffi::c_void,
    };
    SendMessageW(
        pane,
        WM_COPYDATA,
        Some(WPARAM(0)),
        Some(LPARAM(&mut copy as *mut TestCopyData as isize)),
    );
    let text = std::fs::read_to_string(&response).expect("pane probe response must be written");
    let _ = std::fs::remove_file(&response);
    text
}

#[test]
fn history_source_combo_is_vertically_aligned_with_change_caption() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let identity = ("src/alpha.rs".to_owned(), "shell".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity],
        sources: vec![soda_windows::NativeSourceEntry {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            label: "Recent change".to_owned(),
            author: Some("Marcus Markiewicz".to_owned()),
            date: Some("2026-11-24".to_owned()),
        }],
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };

    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|error| error.to_string())?;
            let caption = GetDlgItem(Some(frame), 82).map_err(|error| error.to_string())?;
            let combo = GetDlgItem(Some(frame), 24).map_err(|error| error.to_string())?;
            let mut caption_rect = RECT::default();
            let mut combo_rect = RECT::default();
            GetWindowRect(caption, &mut caption_rect).map_err(|error| error.to_string())?;
            GetWindowRect(combo, &mut combo_rect).map_err(|error| error.to_string())?;
            let caption_center = caption_rect.top + (caption_rect.bottom - caption_rect.top) / 2;
            let combo_center = combo_rect.top + (combo_rect.bottom - combo_rect.top) / 2;
            assert_eq!(
                caption_center, combo_center,
                "Change caption and history picker button must share a visual center; caption={caption_rect:?}, combo={combo_rect:?}"
            );
            let labels: Vec<String> = probe_pane_text(frame, 3)
                .lines()
                .map(str::to_owned)
                .collect();
            assert_eq!(
                labels.get(1).map(String::as_str),
                Some("aaaaaaaa · 2026-11-24 · Marcus Markiewicz — Recent change")
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|error| error.to_string())?;
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
}

#[test]
fn native_shell_command_dispatch_obeys_loading_and_restores_source_actions() {
    use soda_ui_contract::ViewerAdopt;
    use soda_windows::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let first = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
    let second = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_owned();
    let identity = ("src/alpha.rs".to_owned(), "shell".to_owned());
    let sources = vec![
        soda_windows::NativeSourceEntry::new(first.clone(), "First"),
        soda_windows::NativeSourceEntry::new(second.clone(), "Second"),
    ];
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity.clone()],
        sources: sources.clone(),
        source_identity: SourceIdentity::History { oid: first.clone() },
        bound_oid: Some(first.clone()),
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|error| error.to_string())?;
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(66)), None);
            assert!(matches!(
                received.try_recv().unwrap(),
                SourceLiveCommand::Refresh
            ));
            let loading = SourceViewerAdopt {
                actions_enabled: false,
                navigation_row: None,
                merge_files: Vec::new(),
                merge_transaction: None,
                inline_notes: Default::default(),
                adopt: ViewerAdopt {
                    generation: 1,
                    loading: true,
                    error: None,
                    files: vec![fixture("src/alpha.rs")],
                    selected: 0,
                    destination_line: None,
                    navigation_command_id: None,
                    active_file_identity: Some(identity.clone()),
                    file_identities: vec![identity],
                },
                sources,
                source_identity: SourceIdentity::History { oid: first.clone() },
                bound_oid: Some(first.clone()),
                pending_oid: None,
                binding_revision: 1,
                inventory_revision: 1,
            };
            pending.lock().unwrap().push_back(loading.clone());
            let ui_thread = soda_windows::current_ui_thread();
            soda_windows::wake_ui_thread(ui_thread)?;
            let handle = frame.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(handle as *mut _);
                let proof = std::panic::catch_unwind(|| {
                    let toolbar = find_child(frame, w!("ToolbarWindow32"));
                    // Use the existing source-adoption test's admission budget and poll interval.
                    let wait = |enabled: bool| {
                        let deadline = Instant::now() + Duration::from_secs(10);
                        while (SendMessageW(toolbar, TB_ISBUTTONENABLED, Some(WPARAM(66)), None).0
                            != 0)
                            != enabled
                        {
                            assert!(
                                Instant::now() < deadline,
                                "source command availability did not converge"
                            );
                            std::thread::yield_now();
                        }
                        println!(
                            "native-source-command-state: enabled={enabled}; raw={}",
                            SendMessageW(toolbar, TB_ISBUTTONENABLED, Some(WPARAM(66)), None).0
                        );
                    };
                    wait(false);
                    for command in [66, 71, 72] {
                        assert_eq!(
                            GetMenuState(GetMenu(frame), command as u32, MF_BYCOMMAND)
                                & MF_GRAYED.0,
                            MF_GRAYED.0,
                            "loading is visibly disabled in the shared menu state"
                        );
                        assert_eq!(
                            SendMessageW(toolbar, TB_ISBUTTONENABLED, Some(WPARAM(command)), None)
                                .0,
                            0,
                            "loading is visibly disabled in the toolbar"
                        );
                        // Both direct and accelerator-style WM_COMMAND reach the same dispatch.
                        for notification in [0, 1] {
                            SendMessageW(
                                frame,
                                WM_COMMAND,
                                Some(WPARAM(command | (notification << 16))),
                                None,
                            );
                        }
                    }
                    let current_source = probe_pane_text(frame, 4);
                    assert!(
                        current_source.starts_with(&first[..8]),
                        "disabled source commands preserve the accepted history selection, got {current_source:?}"
                    );
                    let mut ready = loading;
                    ready.adopt.loading = false;
                    pending.lock().unwrap().push_back(ready.clone());
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    wait(true);
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(72)), None);
                    assert!(
                        matches!(received.try_recv().unwrap(),
                            SourceLiveCommand::RequestHistory {
                                oid, generation: 2, binding_revision: 1, inventory_revision: 1,
                                source_identity: SourceIdentity::History { oid: owner },
                            } if oid == second && owner == first),
                        "the next actor command is the newly enabled history request"
                    );
                    ready.source_identity = SourceIdentity::History {
                        oid: second.clone(),
                    };
                    ready.bound_oid = Some(second.clone());
                    ready.adopt.generation = 2;
                    ready.binding_revision = 2;
                    ready.inventory_revision = 2;
                    pending.lock().unwrap().push_back(ready);
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !probe_pane_text(frame, 4).starts_with(&second[..8]) {
                        assert!(
                            Instant::now() < deadline,
                            "accepted history did not converge"
                        );
                        std::thread::yield_now();
                    }
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(71)), None);
                    assert!(matches!(received.try_recv().unwrap(),
                        SourceLiveCommand::RequestHistory { oid, generation: 3,
                            source_identity: SourceIdentity::History { oid: owner }, .. }
                        if oid == first && owner == second));
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(66)), None);
                    assert!(matches!(
                        received.try_recv().unwrap(),
                        SourceLiveCommand::Refresh
                    ));
                });
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                proof
            }));
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

unsafe extern "system" fn own_frame(hwnd: HWND, value: LPARAM) -> BOOL {
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut class = [0; 64];
        let n = GetClassNameW(hwnd, &mut class);
        if pid == std::process::id()
            && String::from_utf16_lossy(&class[..n as usize]) == "SodaNativeReview"
        {
            *(value.0 as *mut HWND) = hwnd;
        }
    }
    true.into()
}

fn fixture(path: &str) -> TextFile {
    let mut text = String::new();
    let mut rows = Vec::new();
    for number in 1..=50 {
        let start = text.len();
        text.push_str(&format!("source line {number}\n"));
        let span = SourceLine {
            number,
            start: Utf8Offset(start),
            end: Utf8Offset(text.len()),
        };
        rows.push(DisplayRow {
            kind: if number == 25 {
                RowKind::Insert
            } else {
                RowKind::Context
            },
            old: Some(span),
            new: Some(span),
        });
    }
    TextFile {
        path: path.to_owned(),
        status: None,
        notice: None,
        old: TextSnapshot::new(text.clone()),
        new: TextSnapshot::new(text),
        rows,
    }
}

unsafe fn find_child(frame: HWND, class: PCWSTR) -> HWND {
    unsafe { FindWindowExW(Some(frame), None, class, None).unwrap() }
}

#[test]
fn reference_context_band_has_document_padding_and_the_reference_height() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let pane = find_child(frame, w!("SodaNativeDiffPane"));
            SendMessageW(pane, WM_VSCROLL, Some(WPARAM(SB_TOP.0 as usize)), None);
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(pane);
            assert!(dpi > 0);
            let mut rect = RECT::default();
            GetClientRect(pane, &mut rect).map_err(|e| e.to_string())?;
            assert!(rect.right > 0 && rect.bottom >= ((27 * dpi + 48) / 96) as i32);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_source_scrollbar_uses_the_same_native_dark_theme_as_the_tree() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let files = (0..64)
        .map(|index| fixture(&format!("src/file_{index:03}.rs")))
        .collect();
    soda_windows::run(
        files,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let pane = find_child(frame, w!("SodaNativeDiffPane"));
            let tree = find_child(frame, WC_TREEVIEWW);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(63)), None);
            SendMessageW(pane, WM_VSCROLL, Some(WPARAM(SB_TOP.0 as usize)), None);
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN | RDW_FRAME,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let track = |control| -> Result<windows::Win32::Foundation::COLORREF, String> {
                let mut client = windows::Win32::Foundation::RECT::default();
                GetClientRect(control, &mut client).map_err(|e| e.to_string())?;
                let mut bounds = windows::Win32::Foundation::RECT::default();
                GetWindowRect(control, &mut bounds).map_err(|e| e.to_string())?;
                let width = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                    SM_CXVSCROLL,
                    windows::Win32::UI::HiDpi::GetDpiForWindow(control),
                );
                with_printed_window(
                    control,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    PW_RENDERFULLCONTENT,
                    |dc| {
                        GetPixel(
                            dc,
                            client.right + width / 2,
                            (client.bottom - width - 2).max(0),
                        )
                    },
                )
            };
            assert_eq!(
                track(pane)?,
                track(tree)?,
                "both real scrollbars must use the same theme"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn compact_layout_omits_header_and_column_bars() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let pane = find_child(frame, w!("SodaNativeDiffPane"));
            let mut origin = windows::Win32::Foundation::POINT::default();
            windows::Win32::Graphics::Gdi::ClientToScreen(frame, &mut origin)
                .ok()
                .map_err(|e| e.to_string())?;
            let mut toolbar_rect = windows::Win32::Foundation::RECT::default();
            let mut pane_rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(toolbar, &mut toolbar_rect).map_err(|e| e.to_string())?;
            GetWindowRect(pane, &mut pane_rect).map_err(|e| e.to_string())?;
            assert!(
                GetDlgItem(Some(frame), 61).is_err(),
                "top file-name bar must be removed"
            );
            assert!(
                GetDlgItem(Some(frame), 80).is_err(),
                "Base / Working copy column header bar must be removed"
            );
            assert_eq!(
                toolbar_rect.top, origin.y,
                "toolbar must sit directly at the top of the frame client area"
            );
            assert_eq!(
                pane_rect.top, toolbar_rect.bottom,
                "diff pane must start directly below the toolbar"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_live_tree_has_the_verified_repository_root() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let identity = ("src/alpha.rs".to_owned(), "active".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    soda_windows::run_live_sources_with_repository(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let mut caption = vec![0; "reference-repo".encode_utf16().count() + 1];
            let mut item = TVITEMW {
                mask: TVIF_TEXT,
                hItem: HTREEITEM(
                    SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_ROOT as usize)),
                        None,
                    )
                    .0,
                ),
                pszText: windows::core::PWSTR(caption.as_mut_ptr()),
                cchTextMax: caption.len() as i32,
                ..Default::default()
            };
            SendMessageW(
                tree,
                TVM_GETITEMW,
                None,
                Some(LPARAM(&mut item as *mut _ as isize)),
            );
            let end = caption.iter().position(|&ch| ch == 0).unwrap();
            let caption = String::from_utf16_lossy(&caption[..end]);
            item.mask = TVIF_IMAGE | TVIF_STATE;
            item.stateMask = TVIS_BOLD;
            let mut images = Vec::new();
            let mut root_bold = false;
            for depth in 0..4 {
                SendMessageW(
                    tree,
                    TVM_GETITEMW,
                    None,
                    Some(LPARAM(&mut item as *mut _ as isize)),
                );
                if depth == 0 {
                    root_bold = item.state.0 & TVIS_BOLD.0 == TVIS_BOLD.0;
                }
                images.push(item.iImage);
                item.hItem = HTREEITEM(
                    SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_CHILD as usize)),
                        Some(LPARAM(item.hItem.0)),
                    )
                    .0,
                );
            }
            assert_eq!(
                (caption, images, root_bold),
                ("reference-repo".to_owned(), vec![1, 2, 1, 0], true)
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
        runtime,
        None,
        Some(std::path::PathBuf::from(r"C:\work\reference-repo")),
    )
    .unwrap();
}

#[test]
fn reference_menu_order_includes_a_real_help_menu() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let menu = GetMenu(frame);
            let labels: Vec<_> = (0..GetMenuItemCount(Some(menu)))
                .map(|index| {
                    let mut item = MENUITEMINFOW {
                        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_STRING,
                        ..Default::default()
                    };
                    GetMenuItemInfoW(menu, index as u32, true, &mut item).unwrap();
                    let mut text = vec![0; item.cch as usize + 1];
                    item.dwTypeData = windows::core::PWSTR(text.as_mut_ptr());
                    item.cch = text.len() as u32;
                    GetMenuItemInfoW(menu, index as u32, true, &mut item).unwrap();
                    String::from_utf16_lossy(&text[..item.cch as usize]).replace('&', "")
                })
                .collect();
            assert_eq!(
                labels,
                ["File", "Edit", "View", "Navigate", "Actions", "Review", "Help"]
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_window_uses_the_blue_sd_application_badge() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let icon = HICON(GetClassLongPtrW(frame, GCLP_HICON) as *mut _);
            let screen = GetDC(Some(frame));
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, 32, 32);
            let previous = SelectObject(memory, bitmap.into());
            let pixel = if icon.is_invalid() {
                windows::Win32::Foundation::COLORREF(0)
            } else {
                DrawIconEx(memory, 0, 0, icon, 32, 32, 0, None, DI_NORMAL)
                    .map_err(|e| e.to_string())?;
                GetPixel(memory, 16, 4)
            };
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(Some(frame), screen);
            assert_eq!(pixel, windows::Win32::Foundation::COLORREF(0x00755835));
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_source_picker_has_its_caption_and_tree_fills_to_status() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let identity = ("src/alpha.rs".to_owned(), "default".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity],
        sources: vec![soda_windows::NativeSourceEntry::new(
            "a".repeat(40),
            "Previous change",
        )],
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let caption = GetDlgItem(Some(frame), 82).map_err(|e| e.to_string())?;
            let mut text = vec![0; GetWindowTextLengthW(caption) as usize + 1];
            let length = GetWindowTextW(caption, &mut text) as usize;
            assert_eq!(String::from_utf16_lossy(&text[..length]), "Change");
            let mut tree = windows::Win32::Foundation::RECT::default();
            let mut status = windows::Win32::Foundation::RECT::default();
            GetWindowRect(find_child(frame, w!("SysTreeView32")), &mut tree)
                .map_err(|e| e.to_string())?;
            GetWindowRect(GetDlgItem(Some(frame), 14).unwrap(), &mut status)
                .map_err(|e| e.to_string())?;
            assert_eq!(
                tree.bottom, status.top,
                "sidebar tree fills directly to the status bar without a bottom sidebar footer"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
}

#[test]
fn approved_layout_aligns_headers_above_compact_toolbar() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let mut source = windows::Win32::Foundation::RECT::default();
            let mut toolbar = windows::Win32::Foundation::RECT::default();
            let mut pane = windows::Win32::Foundation::RECT::default();
            let mut tree = windows::Win32::Foundation::RECT::default();
            let mut status = windows::Win32::Foundation::RECT::default();
            GetWindowRect(GetDlgItem(Some(frame), 81).unwrap(), &mut source)
                .map_err(|e| e.to_string())?;
            GetWindowRect(find_child(frame, w!("ToolbarWindow32")), &mut toolbar)
                .map_err(|e| e.to_string())?;
            GetWindowRect(find_child(frame, w!("SodaNativeDiffPane")), &mut pane)
                .map_err(|e| e.to_string())?;
            GetWindowRect(find_child(frame, w!("SysTreeView32")), &mut tree)
                .map_err(|e| e.to_string())?;
            GetWindowRect(GetDlgItem(Some(frame), 14).unwrap(), &mut status)
                .map_err(|e| e.to_string())?;
            assert!(
                pane.top == toolbar.bottom && source.top < toolbar.bottom,
                "sidebar source row starts in the top band beside the toolbar and diff pane starts below toolbar: source={source:?}, toolbar={toolbar:?}, pane={pane:?}"
            );
            assert_eq!(
                tree.bottom, status.top,
                "sidebar tree extends directly to the status bar: tree={tree:?}, status={status:?}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_toolbar_matches_the_sketch_command_order() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            SetWindowPos(frame, None, 0, 0, 1656, 1040, SWP_NOMOVE | SWP_NOZORDER)
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let count = SendMessageW(toolbar, TB_BUTTONCOUNT, None, None).0;
            let mut visible = Vec::new();
            for index in 0..count {
                let mut button = TBBUTTON::default();
                assert_ne!(
                    SendMessageW(
                        toolbar,
                        TB_GETBUTTON,
                        Some(WPARAM(index as usize)),
                        Some(LPARAM(&mut button as *mut _ as isize)),
                    )
                    .0,
                    0
                );
                if button.fsStyle & BTNS_SEP as u8 == 0
                    && button.fsState & TBSTATE_HIDDEN as u8 == 0
                {
                    visible.push(button.idCommand);
                }
            }
            // Retained controls keep their relative order from the approved toolbar,
            // with Reviewed (89) and Copy all (49) placed after display toggles.
            assert_eq!(visible, [66, 62, 63, 64, 65, 85, 86, 89, 49, 7, 79, 8, 73]);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_toolbar_segments_have_connected_edges() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            RedrawWindow(Some(toolbar), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let mut button = windows::Win32::Foundation::RECT::default();
            assert_ne!(
                SendMessageW(
                    toolbar,
                    TB_GETRECT,
                    Some(WPARAM(62)),
                    Some(LPARAM(&mut button as *mut _ as isize)),
                )
                .0,
                0
            );
            let mut client = windows::Win32::Foundation::RECT::default();
            GetClientRect(toolbar, &mut client).map_err(|e| e.to_string())?;
            let y = (button.top + button.bottom) / 2;
            let colors = with_printed_window(
                toolbar,
                client.right,
                client.bottom,
                PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                |dc| {
                    [
                        GetPixel(dc, button.right - 1, y).0,
                        GetPixel(dc, button.right - 3, y).0,
                    ]
                },
            )?;
            // The approved segment has one shared border, with selection up to that border.
            assert_eq!(colors, [0x0042_3a34, 0x0058_3d26]);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_tree_rows_use_the_sidebar_surface_and_selection_text() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let mut surfaces = Vec::new();
            let inactive_host = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Owned activation probe"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                1,
                1,
                Some(frame),
                None,
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
            for theme in 0..2 {
                if theme == 1 {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                }
                windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(find_child(
                    frame,
                    w!("SodaNativeDiffPane"),
                )))
                .map_err(|e| e.to_string())?;
                windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(inactive_host))
                    .map_err(|e| e.to_string())?;
                RedrawWindow(
                    Some(frame),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
                )
                .ok()
                .map_err(|e| e.to_string())?;
                let item_height = SendMessageW(tree, TVM_GETITEMHEIGHT, None, None).0.max(0);
                assert!(
                    item_height <= 25,
                    "navigation tree rows must stay compact: item_height={item_height}"
                );
                let surface = SendMessageW(tree, TVM_GETBKCOLOR, None, None).0 as u32;
                surfaces.push(surface);
                let caret = SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_CARET as usize)),
                    None,
                );
                let mut text = vec![0u16; 512];
                let mut item = TVITEMW {
                    mask: TVIF_TEXT,
                    hItem: HTREEITEM(caret.0),
                    pszText: windows::core::PWSTR(text.as_mut_ptr()),
                    cchTextMax: text.len() as i32,
                    ..Default::default()
                };
                SendMessageW(
                    tree,
                    TVM_GETITEMW,
                    None,
                    Some(LPARAM(&mut item as *mut _ as isize)),
                );
                let length = text
                    .iter()
                    .position(|value| *value == 0)
                    .unwrap_or(text.len());
                let text = String::from_utf16_lossy(&text[..length]);
                assert!(
                    text.starts_with("M ") || text.starts_with("A ") || text.starts_with("D "),
                    "file tree text must expose a left status prefix: {text:?}"
                );
                let mut row = RECT::default();
                std::ptr::write_unaligned((&mut row as *mut RECT).cast::<isize>(), caret.0);
                assert_ne!(
                    SendMessageW(
                        tree,
                        TVM_GETITEMRECT,
                        Some(WPARAM(1)),
                        Some(LPARAM(&mut row as *mut _ as isize)),
                    )
                    .0,
                    0
                );
                let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(tree);
                let status_width = (18 * dpi as i32 + 48) / 96;
                let mut tree_client = windows::Win32::Foundation::RECT::default();
                GetClientRect(tree, &mut tree_client).map_err(|e| e.to_string())?;
                let accent = if theme == 0 { 0x00ff_ba89 } else { 0x0099_5c24 };
                let has_accent_bar = with_printed_window(
                    tree,
                    tree_client.right,
                    tree_client.bottom,
                    PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                    |dc| {
                        (row.left + status_width..row.left + status_width + 2)
                            .flat_map(|x| (row.top..row.bottom).map(move |y| (x, y)))
                            .any(|(x, y)| GetPixel(dc, x, y).0 == accent)
                    },
                )?;
                assert!(
                    !has_accent_bar,
                    "selected file rows must not paint a vertical accent bar"
                );
            }
            assert_eq!(surfaces, [0x0022_1e1b, 0x00f8_f7f6]);
            DestroyWindow(inactive_host).map_err(|e| e.to_string())?;
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_tree_reserves_a_clean_monospace_status_cell_for_long_names() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture(
            "src/a_very_long_filename_that_must_be_ellipsized_before_the_change_status.rs",
        )],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            RedrawWindow(Some(tree), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let caret = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                None,
            );
            let mut row = RECT::default();
            std::ptr::write_unaligned((&mut row as *mut RECT).cast::<isize>(), caret.0);
            SendMessageW(
                tree,
                TVM_GETITEMRECT,
                None,
                Some(LPARAM(&mut row as *mut _ as isize)),
            );
            let mut client = RECT::default();
            GetClientRect(tree, &mut client).map_err(|e| e.to_string())?;
            let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(tree) as f32 / 96.0;
            // The status glyph is a left-side tree status prefix. The native
            // tree item exposes it as the first character and the custom
            // postpaint owns the compact monospace cell.
            let status_width = (18.0 * scale).round() as i32;
            assert!(
                row.right - row.left >= status_width,
                "tree row must reserve the left status cell"
            );
            let mut text = vec![0u16; 512];
            let mut item = TVITEMW {
                mask: TVIF_TEXT,
                hItem: HTREEITEM(caret.0),
                pszText: windows::core::PWSTR(text.as_mut_ptr()),
                cchTextMax: text.len() as i32,
                ..Default::default()
            };
            SendMessageW(
                tree,
                TVM_GETITEMW,
                None,
                Some(LPARAM(&mut item as *mut _ as isize)),
            );
            let length = text
                .iter()
                .position(|value| *value == 0)
                .unwrap_or(text.len());
            let text = String::from_utf16_lossy(&text[..length]);
            assert!(
                text.starts_with("M "),
                "selected added file must expose M as the left status prefix: {text:?}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_toolbar_groups_have_flat_gaps_in_both_themes() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut gaps = Vec::new();
            for theme in 0..2 {
                if theme == 1 {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                }
                RedrawWindow(Some(toolbar), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                    .ok()
                    .map_err(|e| e.to_string())?;
                let mut toolbar_client = RECT::default();
                GetClientRect(toolbar, &mut toolbar_client).map_err(|e| e.to_string())?;
                let mut group_bounds = Vec::new();
                for (left, right) in [(66, 62), (63, 64), (65, 85)] {
                    let mut before = RECT::default();
                    let mut after = RECT::default();
                    for (command, rect) in [(left, &mut before), (right, &mut after)] {
                        if SendMessageW(
                            toolbar,
                            TB_GETRECT,
                            Some(WPARAM(command)),
                            Some(LPARAM(rect as *mut _ as isize)),
                        )
                        .0 == 0
                        {
                            return Err("cannot read toolbar group bounds".to_owned());
                        }
                    }
                    group_bounds.push((before, after));
                }
                let theme_gaps = with_printed_window(
                    toolbar,
                    toolbar_client.right,
                    toolbar_client.bottom,
                    PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                    |dc| {
                        group_bounds
                            .iter()
                            .map(|(before, after)| {
                                let mut colors: Vec<_> = (before.right..after.left)
                                    .map(|x| GetPixel(dc, x, (before.top + before.bottom) / 2).0)
                                    .collect();
                                colors.sort_unstable();
                                colors.dedup();
                                colors
                            })
                            .collect::<Vec<_>>()
                    },
                )?;
                gaps.push(theme_gaps);
            }
            assert_eq!(
                gaps,
                [vec![vec![0x0022_1e1b]; 3], vec![vec![0x00f8_f7f6]; 3],],
                "Refresh, display groups and whitespace controls use plain spacing"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_live_search_repaint_replaces_the_previous_control_background() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use windows::Win32::Graphics::Gdi::*;

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(("src/alpha.rs".to_owned(), "default".to_owned())),
        file_identities: vec![("src/alpha.rs".to_owned(), "default".to_owned())],
        sources: vec![soda_windows::NativeSourceEntry::new(
            "a".repeat(40),
            "Previous change",
        )],
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            let combo = GetDlgItem(Some(frame), 24).map_err(|e| e.to_string())?;
            let mut rect = RECT::default();
            GetClientRect(search, &mut rect).map_err(|e| e.to_string())?;
            let screen = GetDC(Some(frame));
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, rect.right, rect.bottom);
            let previous = SelectObject(memory, bitmap.into());
            let mut colors = Vec::new();
            for theme in 0..2 {
                if theme == 1 {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                }
                // Reuse a surface that contains the source picker, as occurs during layout.
                SendMessageW(
                    combo,
                    WM_PRINT,
                    Some(WPARAM(memory.0 as usize)),
                    Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
                );
                SendMessageW(
                    search,
                    WM_PRINTCLIENT,
                    Some(WPARAM(memory.0 as usize)),
                    Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
                );
                colors.push(GetPixel(memory, rect.right * 3 / 4, rect.bottom / 2).0);
            }
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(Some(frame), screen);
            assert_eq!(
                colors,
                [0x001d_1916, 0x00ff_ffff],
                "the search field must paint its own dark/light background over reused source-picker pixels"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
}

#[test]
fn reference_live_source_picker_uses_light_grey_with_dark_text_in_dark_mode() {
    use soda_windows::{SourceIdentity, SourceRuntime};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use windows::Win32::Graphics::Gdi::*;

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(("src/alpha.rs".to_owned(), "default".to_owned())),
        file_identities: vec![("src/alpha.rs".to_owned(), "default".to_owned())],
        sources: vec![soda_windows::NativeSourceEntry::new(
            "a".repeat(40),
            "Previous change",
        )],
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let combo = GetDlgItem(Some(frame), 24).map_err(|e| e.to_string())?;
            let mut rect = RECT::default();
            GetClientRect(combo, &mut rect).map_err(|e| e.to_string())?;
            let screen = GetDC(Some(frame));
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, rect.right, rect.bottom);
            let previous = SelectObject(memory, bitmap.into());
            SendMessageW(
                combo,
                WM_PRINT,
                Some(WPARAM(memory.0 as usize)),
                Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
            );
            let has_dark_surface = (2..rect.bottom - 2).any(|y| {
                (2..rect.right - 2).any(|x| {
                    let px = GetPixel(memory, x, y).0;
                    let r = px & 0xff;
                    let g = (px >> 8) & 0xff;
                    let b = (px >> 16) & 0xff;
                    r < 45 && g < 50 && b < 60 && (r > 0 || g > 0 || b > 0)
                })
            });
            let light_text = (2..rect.bottom - 2).any(|y| {
                (2..rect.right - 2).any(|x| {
                    let px = GetPixel(memory, x, y).0;
                    let r = px & 0xff;
                    let g = (px >> 8) & 0xff;
                    let b = (px >> 16) & 0xff;
                    r > 150 && g > 150 && b > 150
                })
            });
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(Some(frame), screen);
            assert!(
                has_dark_surface && light_text,
                "dark-mode source picker button must render a dark surface with readable light text; has_dark_surface={has_dark_surface}, light_text={light_text}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
}

// Guards against CI runs 46480835511 (`reference_search_typing_preserves_the_field_frame`)
// and 46325635938 (`menu_bottom_rule_matches_the_theme_after_nonclient_repaint`), where
// `with_printed_window(..., PW_RENDERFULLCONTENT)` read an uncomposited or previous-theme
// DWM frame immediately after `RedrawWindow`. Six steps cover three full Dark/Light and
// full/narrow width transitions; without a DWM presentation fence, step 1 fails locally.
#[test]
fn printed_window_reflects_theme_switch_and_resize_without_stale_frame() {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let field = GetDlgItem(Some(frame), 87).map_err(|e| e.to_string())?;
            let mut initial = RECT::default();
            GetWindowRect(frame, &mut initial).map_err(|e| e.to_string())?;
            let mut dark = true;
            for step in 0..6 {
                let width = if step % 2 == 0 {
                    initial.right - initial.left
                } else {
                    (initial.right - initial.left) * 3 / 4
                };
                MoveWindow(
                    frame,
                    initial.left,
                    initial.top,
                    width,
                    initial.bottom - initial.top,
                    true,
                )
                .map_err(|e| e.to_string())?;
                RedrawWindow(
                    Some(frame),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
                )
                .ok()
                .map_err(|e| e.to_string())?;
                let mut rect = RECT::default();
                GetWindowRect(field, &mut rect).map_err(|e| e.to_string())?;
                let mut origin = POINT {
                    x: rect.left,
                    y: rect.top,
                };
                ScreenToClient(frame, &mut origin)
                    .ok()
                    .map_err(|e| e.to_string())?;
                let mut client_rect = RECT::default();
                GetClientRect(frame, &mut client_rect).map_err(|e| e.to_string())?;
                let expected = if dark { 0x0022_1e1b } else { 0x00f8_f7f6 };
                let actual = with_printed_window(
                    frame,
                    client_rect.right,
                    client_rect.bottom,
                    PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                    |dc| GetPixel(dc, origin.x, origin.y).0,
                )?;
                assert_eq!(
                    actual, expected,
                    "step {step} (dark={dark}) captured stale frame at ({},{}): actual={actual:#08x}, expected={expected:#08x}",
                    origin.x, origin.y
                );
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                dark = !dark;
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_search_typing_preserves_the_field_frame() {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            let field = GetDlgItem(Some(frame), 87).map_err(|e| e.to_string())?;
            let mut initial = RECT::default();
            GetWindowRect(frame, &mut initial).map_err(|e| e.to_string())?;
            for resize in [false, true, false] {
                if resize {
                    MoveWindow(
                        frame,
                        initial.left,
                        initial.top,
                        (initial.right - initial.left) * 3 / 4,
                        initial.bottom - initial.top,
                        true,
                    )
                    .map_err(|e| e.to_string())?;
                }
                RedrawWindow(
                    Some(frame),
                    None,
                    None,
                    RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
                )
                .ok()
                .map_err(|e| e.to_string())?;
                let mut rect = RECT::default();
                GetWindowRect(field, &mut rect).map_err(|e| e.to_string())?;
                let mut origin = POINT {
                    x: rect.left,
                    y: rect.top,
                };
                ScreenToClient(frame, &mut origin)
                    .ok()
                    .map_err(|e| e.to_string())?;
                let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(frame) as f32 / 96.0;
                let width = rect.right - rect.left;
                let height = rect.bottom - rect.top;
                let icon_width = (30.0 * scale).round() as i32;
                let mut client_rect = RECT::default();
                GetClientRect(frame, &mut client_rect).map_err(|e| e.to_string())?;
                let fixed_pixels = with_printed_window(
                    frame,
                    client_rect.right,
                    client_rect.bottom,
                    PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                    |dc| {
                        let mut pixels = Vec::new();
                        for y in 0..height {
                            for x in 0..width {
                                if x < icon_width || y == 0 || y == height - 1 {
                                    pixels.push((
                                        origin.x + x,
                                        origin.y + y,
                                        GetPixel(dc, origin.x + x, origin.y + y),
                                    ));
                                }
                            }
                        }
                        pixels
                    },
                )?;
                let assert_field = || -> Result<(), String> {
                    let actual = with_printed_window(
                        frame,
                        client_rect.right,
                        client_rect.bottom,
                        PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                        |dc| {
                            fixed_pixels
                                .iter()
                                .map(|(x, y, _)| GetPixel(dc, *x, *y))
                                .collect::<Vec<_>>()
                        },
                    )?;
                    for ((x, y, expected), actual) in fixed_pixels.iter().zip(actual) {
                        assert_eq!(
                            actual, *expected,
                            "editing must preserve Find icon/border pixel ({x},{y})"
                        );
                    }
                    Ok(())
                };
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(search));
                let dc = GetDC(Some(search));
                let font = HFONT(SendMessageW(search, WM_GETFONT, None, None).0 as *mut _);
                let previous = SelectObject(dc, font.into());
                let mut glyph = windows::Win32::Foundation::SIZE::default();
                GetTextExtentPoint32W(dc, &[b'W' as u16], &mut glyph)
                    .ok()
                    .map_err(|e| e.to_string())?;
                SelectObject(dc, previous);
                ReleaseDC(Some(search), dc);
                let mut client = RECT::default();
                GetClientRect(search, &mut client).map_err(|e| e.to_string())?;
                // The measured glyph count exceeds the available native text width.
                let glyphs = client.right / glyph.cx + 1;
                for index in 0..glyphs {
                    SendMessageW(search, WM_CHAR, Some(WPARAM('W' as usize)), None);
                    if index == 0 || index == glyphs - 1 {
                        assert_field()?;
                    }
                }
                SendMessageW(search, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                let replacement: Vec<u16> = "alpha"
                    .repeat(glyphs as usize)
                    .encode_utf16()
                    .chain([0])
                    .collect();
                SendMessageW(
                    search,
                    EM_REPLACESEL,
                    Some(WPARAM(1)),
                    Some(LPARAM(replacement.as_ptr() as isize)),
                );
                assert_field()?;
                SendMessageW(search, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                SendMessageW(search, WM_CHAR, Some(WPARAM(8)), None);
                for character in "alpha".chars() {
                    SendMessageW(search, WM_CHAR, Some(WPARAM(character as usize)), None);
                }
                let mut text = vec![0; GetWindowTextLengthW(search) as usize + 1];
                let copied = GetWindowTextW(search, &mut text);
                assert_eq!(String::from_utf16_lossy(&text[..copied as usize]), "alpha");
                assert_field()?;
                SetWindowTextW(search, w!("")).map_err(|e| e.to_string())?;
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_search_constrains_native_edit_within_the_fixed_field() {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            let field = GetDlgItem(Some(frame), 87).map_err(|e| e.to_string())?;
            let mut rect = RECT::default();
            GetWindowRect(field, &mut rect).map_err(|e| e.to_string())?;
            let mut origin = POINT {
                x: rect.left,
                y: rect.top,
            };
            ScreenToClient(frame, &mut origin)
                .ok()
                .map_err(|e| e.to_string())?;
            let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(frame) as f32 / 96.0;
            assert_eq!(
                origin.x,
                (10.0 * scale).round() as i32,
                "the rounded Find field must align with the sidebar inset"
            );
            let mut edit = RECT::default();
            GetWindowRect(search, &mut edit).map_err(|e| e.to_string())?;
            assert_eq!(
                edit.left - rect.left,
                (30.0 * scale).round() as i32,
                "the native Edit clipping rectangle must start after the fixed icon"
            );
            assert_eq!(rect.right - edit.right, (7.0 * scale).round() as i32);
            let dc = GetDC(Some(search));
            let font = HFONT(SendMessageW(search, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut metrics).ok().map_err(|e| e.to_string())?;
            SelectObject(dc, previous);
            ReleaseDC(Some(search), dc);
            let mut text_origin = POINT::default();
            ClientToScreen(search, &mut text_origin)
                .ok()
                .map_err(|e| e.to_string())?;
            let inset = windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                SM_CYEDGE,
                windows::Win32::UI::HiDpi::GetDpiForWindow(search),
            );
            let mut formatting = RECT::default();
            SendMessageW(
                search,
                EM_GETRECT,
                None,
                Some(LPARAM(&mut formatting as *mut _ as isize)),
            );
            assert_eq!(
                text_origin.y - rect.top + metrics.tmHeight + inset,
                rect.bottom - rect.top,
                "the native text line must end at the bottom inside edge of the Find field; formatting={formatting:?}, font_height={}, ascent={}, descent={}", metrics.tmHeight, metrics.tmAscent, metrics.tmDescent
            );
            let hit_x = (rect.left + rect.right) / 2;
            let hit_y = rect.top + inset;
            assert_eq!(
                SendMessageW(
                    field,
                    WM_NCHITTEST,
                    None,
                    Some(LPARAM(
                        ((hit_x as u32 & 0xffff) | ((hit_y as u32 & 0xffff) << 16)) as isize,
                    )),
                )
                .0,
                HTCLIENT as isize,
                "the padding above the text must remain part of the clickable Find field"
            );
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(frame));
            let click = LPARAM(
                (((hit_x - rect.left) as u32 & 0xffff)
                    | (((hit_y - rect.top) as u32 & 0xffff) << 16))
                    as isize,
            );
            SendMessageW(field, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(click));
            SendMessageW(field, WM_LBUTTONUP, None, Some(click));
            assert_eq!(
                windows::Win32::UI::Input::KeyboardAndMouse::GetFocus(),
                search,
                "clicking the upper field padding must focus the native Edit"
            );
            let text: Vec<u16> = "test".encode_utf16().chain([0]).collect();
            SetWindowTextW(search, PCWSTR(text.as_ptr())).map_err(|e| e.to_string())?;
            let icon_after_edit = with_printed_window(
                field,
                rect.right - rect.left,
                rect.bottom - rect.top,
                PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                |dc| {
                    (0..rect.bottom - rect.top).any(|y| {
                        (0..(30.0 * scale).round() as i32)
                            .any(|x| GetPixel(dc, x, y).0 == 0x00ae_a39a)
                    })
                },
            )?;
            assert!(
                icon_after_edit,
                "editing the native search text must preserve its painted icon before a parent redraw"
            );
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let mut client = RECT::default();
            GetClientRect(frame, &mut client).map_err(|e| e.to_string())?;
            let clear = GetDlgItem(Some(frame), 88).map_err(|e| e.to_string())?;
            let mut clear_bounds = RECT::default();
            GetWindowRect(clear, &mut clear_bounds).map_err(|e| e.to_string())?;
            let mut clear_origin = POINT {
                x: clear_bounds.left,
                y: clear_bounds.top,
            };
            ScreenToClient(frame, &mut clear_origin)
                .ok()
                .map_err(|e| e.to_string())?;
            let screen = GetDC(Some(frame));
            let memory = CreateCompatibleDC(Some(screen));
            let bitmap =
                CreateCompatibleBitmap(screen, client.right - client.left, client.bottom - client.top);
            let previous = SelectObject(memory, bitmap.into());
            PrintWindow(frame, memory, 1).ok().map_err(|e| e.to_string())?;
            let search_height = rect.bottom - rect.top;
            let text_left = origin.x + (30.0 * scale).round() as i32;
            let mut icon_y = Vec::new();
            let mut text_y = Vec::new();
            let mut clear_y = Vec::new();
            for y in origin.y - 8..origin.y + search_height + 8 {
                for x in origin.x..origin.x + rect.right - rect.left {
                    let pixel = GetPixel(memory, x, y).0;
                    if x < text_left && pixel == 0x00ae_a39a {
                        icon_y.push(y);
                    }
                    if x >= text_left && pixel == 0x00e8_e4e1 {
                        text_y.push(y);
                    }
                    let red = pixel & 0xff;
                    let green = (pixel >> 8) & 0xff;
                    let blue = (pixel >> 16) & 0xff;
                    if x >= clear_origin.x
                        && x < clear_origin.x + clear_bounds.right - clear_bounds.left
                        && y >= clear_origin.y
                        && y < clear_origin.y + clear_bounds.bottom - clear_bounds.top
                        && red > green + blue
                    {
                        clear_y.push(y);
                    }
                }
            }
            SelectObject(memory, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(memory);
            ReleaseDC(Some(frame), screen);
            assert!(!icon_y.is_empty(), "search icon pixels must be captured");
            assert!(!text_y.is_empty(), "search text pixels must be captured");
            assert!(!clear_y.is_empty(), "red clear icon pixels must be captured");
            let field_center = origin.y as f32 + search_height as f32 / 2.0;
            let centers = [("search", icon_y), ("clear", clear_y)].map(|(name, pixels)| {
                let center =
                    (*pixels.iter().min().unwrap() + *pixels.iter().max().unwrap() + 1) as f32 / 2.0;
                (name, center)
            });
            assert!(
                centers
                    .iter()
                    .all(|(_, center)| (center - field_center).abs() <= 0.5),
                "both icon ink bounds must be vertically centered in the Find field; centers={centers:?}, field_center={field_center}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_footer_exposes_real_file_source_and_change_line() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut file = fixture("src/alpha.rs");
    file.rows.push(DisplayRow {
        kind: RowKind::Delete,
        old: Some(SourceLine {
            number: 51,
            start: Utf8Offset(0),
            end: Utf8Offset(5),
        }),
        new: None,
    });
    soda_windows::run(
        vec![file],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let status = GetDlgItem(Some(frame), 14).map_err(|e| e.to_string())?;
            RedrawWindow(Some(status), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let mut text = vec![0; GetWindowTextLengthW(status) as usize + 1];
            let length = GetWindowTextW(status, &mut text);
            assert_eq!(
                String::from_utf16_lossy(&text[..length as usize])
                    .lines()
                    .last(),
                Some("1 file | Read-only snapshot | src/alpha.rs +1 -1 | Ln 25 | UTF-8")
            );
            let mut bounds = windows::Win32::Foundation::RECT::default();
            GetClientRect(status, &mut bounds).map_err(|e| e.to_string())?;
            let (insert_pixels, delete_pixels) = with_printed_window(
                status,
                bounds.right,
                bounds.bottom,
                PW_RENDERFULLCONTENT,
                |dc| {
                    let mut insert = 0usize;
                    let mut delete = 0usize;
                    for y in 1..bounds.bottom {
                        for x in 0..bounds.right {
                            let pixel = GetPixel(dc, x, y).0;
                            let r = (pixel & 0xff) as i32;
                            let g = ((pixel >> 8) & 0xff) as i32;
                            let b = ((pixel >> 16) & 0xff) as i32;
                            if r > 140 && g > 120 && r - b > 45 && g - b > 35 {
                                insert += 1;
                            }
                            if r > 140 && r - g > 35 && r - b > 30 && (g - b).abs() < 25 {
                                delete += 1;
                            }
                        }
                    }
                    (insert, delete)
                },
            )?;
            assert!(
                insert_pixels > 0 && delete_pixels > 0,
                "bottom status bar must paint colored +X and -Y counts: insert_pixels={insert_pixels}, delete_pixels={delete_pixels}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reference_menu_band_uses_the_sidebar_surface() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let menu = GetMenu(frame);
            let mut last = RECT::default();
            GetMenuItemRect(
                Some(frame),
                menu,
                (GetMenuItemCount(Some(menu)) - 1) as u32,
                &mut last,
            )
            .map_err(|e| e.to_string())?;
            let mut bounds = RECT::default();
            GetWindowRect(frame, &mut bounds).map_err(|e| e.to_string())?;
            let color = with_printed_window(
                frame,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                PW_RENDERFULLCONTENT,
                |dc| {
                    GetPixel(
                        dc,
                        last.right - bounds.left + 10,
                        (last.top + last.bottom) / 2 - bounds.top,
                    )
                    .0
                },
            )?;
            assert_eq!(color, 0x0022_1e1b);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn first_menu_label_uses_the_reference_left_inset() {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            SendMessageW(
                frame,
                WM_CHANGEUISTATE,
                Some(WPARAM(UIS_SET as usize | ((UISF_HIDEACCEL as usize) << 16))),
                None,
            );
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            let mut item = RECT::default();
            GetMenuItemRect(Some(frame), GetMenu(frame), 0, &mut item)
                .map_err(|e| e.to_string())?;
            let mut bounds = RECT::default();
            GetWindowRect(frame, &mut bounds).map_err(|e| e.to_string())?;
            let width = item.right - item.left;
            let height = item.bottom - item.top;
            let screen = GetWindowDC(Some(frame));
            let expected = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let old_bitmap = SelectObject(expected, bitmap.into());
            SetDCBrushColor(expected, COLORREF(0x0022_1e1b));
            let mut text = RECT {
                right: width,
                bottom: height,
                ..Default::default()
            };
            FillRect(expected, &text, HBRUSH(GetStockObject(DC_BRUSH).0));
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(frame);
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                dpi,
            )
            .map_err(|e| e.to_string())?;
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            let old_font = SelectObject(expected, font.into());
            SetBkMode(expected, TRANSPARENT);
            SetTextColor(expected, COLORREF(0x00ae_a39a));
            // The approved menu CSS has padding: 0 12px.
            text.left = ((12 * dpi + 48) / 96) as i32;
            let hide =
                SendMessageW(frame, WM_QUERYUISTATE, None, None).0 & UISF_HIDEACCEL as isize != 0;
            DrawTextW(
                expected,
                &mut "&File".encode_utf16().collect::<Vec<_>>(),
                &mut text,
                DT_SINGLELINE
                    | DT_LEFT
                    | DT_VCENTER
                    | if hide {
                        DT_HIDEPREFIX
                    } else {
                        DRAW_TEXT_FORMAT::default()
                    },
            );
            let differences = with_printed_window(
                frame,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                PW_RENDERFULLCONTENT,
                |actual| {
                    (1..height - 1)
                        .flat_map(|y| (0..width).map(move |x| (x, y)))
                        .filter_map(|(x, y)| {
                            let a = GetPixel(
                                actual,
                                item.left - bounds.left + x,
                                item.top - bounds.top + y,
                            )
                            .0;
                            let b = GetPixel(expected, x, y).0;
                            [0, 8, 16]
                                .into_iter()
                                .any(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255) > 1)
                                .then_some((x, y, a, b))
                        })
                        .collect::<Vec<_>>()
                },
            )?;
            SelectObject(expected, old_font);
            SelectObject(expected, old_bitmap);
            DeleteObject(font.into()).ok().map_err(|e| e.to_string())?;
            DeleteObject(bitmap.into())
                .ok()
                .map_err(|e| e.to_string())?;
            DeleteDC(expected).ok().map_err(|e| e.to_string())?;
            ReleaseDC(Some(frame), screen);
            assert!(
                differences.is_empty(),
                "the rendered File label must match the reference left inset: {differences:?}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn menu_bottom_rule_matches_the_theme_after_nonclient_repaint() {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let mut colors = Vec::new();
            for border in [0x0042_3a34, 0x00d8_d2cd] {
                if !colors.is_empty() {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                }
                for active in [true, false, true] {
                    SendMessageW(frame, WM_NCACTIVATE, Some(WPARAM(usize::from(active))), None);
                    RedrawWindow(
                        Some(frame),
                        None,
                        None,
                        RDW_INVALIDATE | RDW_FRAME | RDW_UPDATENOW,
                    )
                    .ok()
                    .map_err(|e| e.to_string())?;
                    let mut client = RECT::default();
                    GetClientRect(frame, &mut client).map_err(|e| e.to_string())?;
                    let mut origin = POINT::default();
                    ClientToScreen(frame, &mut origin).ok().map_err(|e| e.to_string())?;
                    let mut bounds = RECT::default();
                    GetWindowRect(frame, &mut bounds).map_err(|e| e.to_string())?;
                    let row = with_printed_window(
                        frame,
                        bounds.right - bounds.left,
                        bounds.bottom - bounds.top,
                        PW_RENDERFULLCONTENT,
                        |memory| {
                            (0..client.right)
                                .map(|x| {
                                    GetPixel(
                                        memory,
                                        origin.x - bounds.left + x,
                                        origin.y - bounds.top - 1,
                                    )
                                    .0
                                })
                                .collect::<Vec<_>>()
                        },
                    )?;
                    colors.push((row, border));
                }
            }
            for (row, border) in colors {
                // GDI sampling excludes the physical right resize gutter.
                let usable_width = row.len().saturating_sub(8);
                let mismatch = row
                    .iter()
                    .take(usable_width)
                    .enumerate()
                    .find(|(_, color)| **color != border);
                assert!(
                    mismatch.is_none(),
                    "the menu/client boundary must use the theme border: expected={border:#x}, mismatch={:?}, width={}, row_len={}",
                    mismatch,
                    row.len(),
                    row.len()
                );
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    ).unwrap();
}

#[test]
fn toolbar_view_buttons_render_named_icons_in_both_themes() {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut observed = Vec::new();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        // SAFETY: All HWNDs, drawing resources and borrowed messages belong to this ready callback.
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(toolbar);
            let size = ((15 * dpi + 48) / 96) as i32;
            let screen = GetDC(Some(toolbar));
            for (tone, background) in [("dark", 0x0058_3d26), ("light", 0x00fb_eadc)] {
                if tone == "light" {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                }
                for (command, label, asset) in [
                    (62, "Changes", "changes"),
                    (63, "All lines", "all-lines"),
                    (64, "Unified", "unified"),
                    (65, "Split", "split"),
                ] {
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(command)), None);
                    let length =
                        SendMessageW(toolbar, TB_GETBUTTONTEXTW, Some(WPARAM(command)), None).0;
                    if length < 0 {
                        return Err("cannot read the toolbar button name".to_owned());
                    }
                    let mut name = vec![0; length as usize + 1];
                    SendMessageW(
                        toolbar,
                        TB_GETBUTTONTEXTW,
                        Some(WPARAM(command)),
                        Some(LPARAM(name.as_mut_ptr() as isize)),
                    );
                    let mut bounds = RECT::default();
                    if SendMessageW(
                        toolbar,
                        TB_GETRECT,
                        Some(WPARAM(command)),
                        Some(LPARAM(&mut bounds as *mut _ as isize)),
                    )
                    .0 == 0
                    {
                        return Err("cannot read the toolbar button rectangle".to_owned());
                    }
                    let actual = CreateCompatibleDC(Some(screen));
                    let expected = CreateCompatibleDC(Some(screen));
                    let actual_bitmap = CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
                    let expected_bitmap =
                        CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
                    let old_actual = SelectObject(actual, actual_bitmap.into());
                    let old_expected = SelectObject(expected, expected_bitmap.into());
                    let draw = NMCUSTOMDRAW {
                        hdr: NMHDR {
                            hwndFrom: toolbar,
                            code: NM_CUSTOMDRAW,
                            ..Default::default()
                        },
                        dwDrawStage: CDDS_ITEMPREPAINT,
                        hdc: actual,
                        rc: bounds,
                        dwItemSpec: command,
                        ..Default::default()
                    };
                    SendMessageW(
                        frame,
                        WM_NOTIFY,
                        None,
                        Some(LPARAM(&draw as *const _ as isize)),
                    );
                    SetDCBrushColor(expected, COLORREF(background));
                    FillRect(expected, &bounds, HBRUSH(GetStockObject(DC_BRUSH).0));
                    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets")
                        .join(format!("{asset}-{tone}.ico"));
                    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
                    let icon = HICON(
                        LoadImageW(
                            None,
                            PCWSTR(path.as_ptr()),
                            IMAGE_ICON,
                            size,
                            size,
                            LR_LOADFROMFILE,
                        )
                        .map_err(|e| e.to_string())?
                        .0,
                    );
                    let left = (bounds.left + bounds.right - size) / 2;
                    let top = (bounds.top + bounds.bottom - size) / 2;
                    DrawIconEx(expected, left, top, icon, size, size, 0, None, DI_NORMAL)
                        .map_err(|e| e.to_string())?;
                    let pixels = |dc| {
                        (top..top + size)
                            .flat_map(|y| (left..left + size).map(move |x| GetPixel(dc, x, y).0))
                            .collect::<Vec<_>>()
                    };
                    observed.push((
                        tone,
                        label,
                        String::from_utf16_lossy(&name[..length as usize]) == label,
                        pixels(actual) == pixels(expected),
                    ));
                    DestroyIcon(icon).map_err(|e| e.to_string())?;
                    SelectObject(actual, old_actual);
                    SelectObject(expected, old_expected);
                    DeleteObject(actual_bitmap.into())
                        .ok()
                        .map_err(|e| e.to_string())?;
                    DeleteObject(expected_bitmap.into())
                        .ok()
                        .map_err(|e| e.to_string())?;
                    DeleteDC(actual).ok().map_err(|e| e.to_string())?;
                    DeleteDC(expected).ok().map_err(|e| e.to_string())?;
                }
            }
            ReleaseDC(Some(toolbar), screen);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        observed,
        [
            ("dark", "Changes", true, true),
            ("dark", "All lines", true, true),
            ("dark", "Unified", true, true),
            ("dark", "Split", true, true),
            ("light", "Changes", true, true),
            ("light", "All lines", true, true),
            ("light", "Unified", true, true),
            ("light", "Split", true, true),
        ],
        "view buttons must paint their reference icons and retain their names"
    );
}

#[test]
fn toolbar_labels_render_with_the_assigned_ui_font() {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(toolbar);
            let font = SendMessageW(toolbar, WM_GETFONT, None, None);
            let screen = GetDC(Some(toolbar));
            let mut mismatches = Vec::new();
            {
                let (command, label, background, foreground) =
                    (79, "1 of 1", 0x0022_1e1b, 0x00e8_e4e1);
                let mut bounds = RECT::default();
                assert_ne!(
                    SendMessageW(
                        toolbar,
                        TB_GETRECT,
                        Some(WPARAM(command)),
                        Some(LPARAM(&mut bounds as *mut _ as isize))
                    )
                    .0,
                    0
                );
                let actual = CreateCompatibleDC(Some(screen));
                let expected = CreateCompatibleDC(Some(screen));
                let actual_bitmap = CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
                let expected_bitmap = CreateCompatibleBitmap(screen, bounds.right, bounds.bottom);
                let old_actual = SelectObject(actual, actual_bitmap.into());
                let old_expected = SelectObject(expected, expected_bitmap.into());
                let draw = NMCUSTOMDRAW {
                    hdr: NMHDR {
                        hwndFrom: toolbar,
                        code: NM_CUSTOMDRAW,
                        ..Default::default()
                    },
                    dwDrawStage: CDDS_ITEMPREPAINT,
                    hdc: actual,
                    rc: bounds,
                    dwItemSpec: command,
                    ..Default::default()
                };
                // Custom draw receives an arbitrary caller DC, not an already selected toolbar font.
                SelectObject(actual, GetStockObject(SYSTEM_FONT));
                SendMessageW(
                    frame,
                    WM_NOTIFY,
                    None,
                    Some(LPARAM(&draw as *const _ as isize)),
                );
                let height = ((26 * dpi + 48) / 96) as i32;
                let mut text = bounds;
                text.top += ((text.bottom - text.top - height) / 2).max(0);
                text.bottom = (text.top + height).min(bounds.bottom);
                SetDCBrushColor(expected, COLORREF(background));
                FillRect(expected, &bounds, HBRUSH(GetStockObject(DC_BRUSH).0));
                let old_font = SelectObject(expected, HGDIOBJ(font.0 as *mut _));
                SetTextColor(expected, COLORREF(foreground));
                SetBkMode(expected, TRANSPARENT);
                DrawTextW(
                    expected,
                    &mut label.encode_utf16().collect::<Vec<_>>(),
                    &mut text,
                    DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                );
                let differences = (text.top + 2..text.bottom - 3)
                    .flat_map(|y| (text.left + 2..text.right - 2).map(move |x| (x, y)))
                    .filter(|(x, y)| {
                        let a = GetPixel(actual, *x, *y).0;
                        let b = GetPixel(expected, *x, *y).0;
                        [0, 8, 16]
                            .into_iter()
                            .any(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255) > 1)
                    })
                    .count();
                mismatches.push((label, differences));
                SelectObject(expected, old_font);
                SelectObject(actual, old_actual);
                SelectObject(expected, old_expected);
                DeleteObject(actual_bitmap.into())
                    .ok()
                    .map_err(|e| e.to_string())?;
                DeleteObject(expected_bitmap.into())
                    .ok()
                    .map_err(|e| e.to_string())?;
                DeleteDC(actual).ok().map_err(|e| e.to_string())?;
                DeleteDC(expected).ok().map_err(|e| e.to_string())?;
            }
            ReleaseDC(Some(toolbar), screen);
            assert_eq!(mismatches, [("1 of 1", 0)]);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_chrome_uses_the_sketch_font_sizes_and_weights() {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let dpi = GetDpiForWindow(frame) as i32;
            let mut fonts = Vec::new();
            for control in [
                find_child(frame, w!("ToolbarWindow32")),
                GetDlgItem(Some(frame), 14).map_err(|e| e.to_string())?,
                GetDlgItem(Some(frame), 82).map_err(|e| e.to_string())?,
            ] {
                let font = SendMessageW(control, WM_GETFONT, None, None);
                let mut metrics = LOGFONTW::default();
                assert_ne!(
                    GetObjectW(
                        HGDIOBJ(font.0 as *mut _),
                        std::mem::size_of::<LOGFONTW>() as i32,
                        Some((&mut metrics as *mut LOGFONTW).cast()),
                    ),
                    0
                );
                fonts.push((metrics.lfHeight, metrics.lfWeight));
            }
            assert_eq!(
                fonts,
                [
                    (-((11 * dpi + 48) / 96), 400),
                    (-((11 * dpi + 48) / 96), 400),
                    (-((11 * dpi + 48) / 96), 400),
                ]
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_tree_prepaint_preserves_native_default() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let root = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_ROOT as usize)),
                None,
            )
            .0;
            let folder = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CHILD as usize)),
                Some(LPARAM(root)),
            )
            .0;
            let file = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CHILD as usize)),
                Some(LPARAM(folder)),
            )
            .0;
            for (item, l_param) in [(root, -1isize), (folder, -1isize), (file, 0isize)] {
                let mut draw = NMTVCUSTOMDRAW {
                    nmcd: NMCUSTOMDRAW {
                        hdr: NMHDR {
                            hwndFrom: tree,
                            code: NM_CUSTOMDRAW,
                            ..Default::default()
                        },
                        dwDrawStage: CDDS_ITEMPREPAINT,
                        dwItemSpec: item as usize,
                        lItemlParam: LPARAM(l_param),
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let response = SendMessageW(
                    frame,
                    WM_NOTIFY,
                    None,
                    Some(LPARAM(&mut draw as *mut _ as isize)),
                )
                .0;
                if l_param >= 0 {
                    assert_eq!(
                        response & CDRF_SKIPDEFAULT as isize,
                        0,
                        "file prepaint must preserve native icon drawing"
                    );
                    assert_ne!(
                        response & CDRF_NOTIFYPOSTPAINT as isize,
                        0,
                        "file prepaint must retain the icon, name, and status postpaint"
                    );
                } else {
                    assert_eq!(
                        response & CDRF_SKIPDEFAULT as isize,
                        0,
                        "folder prepaint must preserve native icon and label rendering"
                    );
                }
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_tree_has_native_folder_and_file_icons() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            RedrawWindow(
                Some(tree),
                None,
                None,
                RDW_INVALIDATE | RDW_UPDATENOW,
            )
            .ok()
            .map_err(|e| e.to_string())?;
            UpdateWindow(tree).ok().map_err(|e| e.to_string())?;
            let images = HIMAGELIST(
                SendMessageW(
                    tree,
                    TVM_GETIMAGELIST,
                    Some(WPARAM(TVSIL_NORMAL as usize)),
                    None,
                )
                .0,
            );
            assert!(
                ImageList_GetImageCount(images) >= 3,
                "approved sketch needs real native file, folder, and changelist images"
            );
            let mut item = TVITEMW {
                mask: TVIF_IMAGE | TVIF_SELECTEDIMAGE,
                hItem: HTREEITEM(
                    SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_ROOT as usize)),
                        None,
                    )
                    .0,
                ),
                ..Default::default()
            };
            let root = item.hItem;
            assert_eq!(
                SendMessageW(
                    tree,
                    TVM_GETITEMW,
                    None,
                    Some(LPARAM(&mut item as *mut _ as isize))
                )
                .0,
                1
            );
            assert_eq!(
                (item.iImage, item.iSelectedImage),
                (1, 1),
                "the src directory exposes the native folder icon"
            );
            let folder = root;
            let file = HTREEITEM(
                SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_CHILD as usize)),
                    Some(LPARAM(folder.0)),
                )
                .0,
            );
            item.hItem = file;
            assert_eq!(
                SendMessageW(
                    tree,
                    TVM_GETITEMW,
                    None,
                    Some(LPARAM(&mut item as *mut _ as isize))
                )
                .0,
                1
            );
            assert_eq!(
                (item.iImage, item.iSelectedImage),
                (0, 0),
                "the changed file exposes the native file icon"
            );
            let mut tree_client = RECT::default();
            GetClientRect(tree, &mut tree_client).map_err(|e| e.to_string())?;
            let (icon_variants, label_colors) = with_printed_window(
                tree,
                tree_client.right,
                tree_client.bottom,
                PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                |dc| {
                    let mut icon_variants = Vec::new();
                    for handle in [folder, file] {
                        let mut row = RECT::default();
                        let mut label = RECT::default();
                        std::ptr::write_unaligned(
                            (&mut row as *mut RECT).cast::<isize>(),
                            handle.0,
                        );
                        std::ptr::write_unaligned(
                            (&mut label as *mut RECT).cast::<isize>(),
                            handle.0,
                        );
                        assert_ne!(
                            SendMessageW(
                                tree,
                                TVM_GETITEMRECT,
                                Some(WPARAM(0)),
                                Some(LPARAM(&mut row as *mut _ as isize)),
                            )
                            .0,
                            0
                        );
                        assert_ne!(
                            SendMessageW(
                                tree,
                                TVM_GETITEMRECT,
                                Some(WPARAM(1)),
                                Some(LPARAM(&mut label as *mut _ as isize)),
                            )
                            .0,
                            0
                        );
                        let mut colors = Vec::new();
                        for y in row.top..row.bottom {
                            for x in row.left..label.left {
                                colors.push(GetPixel(dc, x, y).0);
                            }
                        }
                        colors.sort_unstable();
                        colors.dedup();
                        icon_variants.push(colors.len());
                    }

                    let mut label = RECT::default();
                    std::ptr::write_unaligned(
                        (&mut label as *mut RECT).cast::<isize>(),
                        file.0 as isize,
                    );
                    assert_ne!(
                        SendMessageW(
                            tree,
                            TVM_GETITEMRECT,
                            Some(WPARAM(1)),
                            Some(LPARAM(&mut label as *mut _ as isize)),
                        )
                        .0,
                        0
                    );
                    let mut label_colors = Vec::new();
                    for y in label.top..label.bottom {
                        for x in label.left..label.right {
                            label_colors.push(GetPixel(dc, x, y).0);
                        }
                    }
                    label_colors.sort_unstable();
                    label_colors.dedup();
                    (icon_variants, label_colors)
                },
            )?;
            assert!(
                icon_variants.iter().all(|count| *count > 1),
                "native folder and file icons must render pixels: icon_variants={icon_variants:?}"
            );
            assert!(
                label_colors.len() > 1,
                "file status and name must render painted text pixels: label_colors={label_colors:?}"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_single_source_has_a_visible_read_only_source_label() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let source = GetDlgItem(Some(frame), 81).map_err(|e| e.to_string())?;
            assert!(IsWindowVisible(source).as_bool());
            let mut text = [0; 128];
            let length = GetWindowTextW(source, &mut text);
            assert_eq!(
                String::from_utf16_lossy(&text[..length as usize]),
                "Read-only snapshot"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn approved_change_position_names_the_measured_change() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let pane = find_child(frame, w!("SodaNativeDiffPane"));
            windows::Win32::Graphics::Gdi::UpdateWindow(pane)
                .ok()
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut text = [0; 128];
            let length = SendMessageW(
                toolbar,
                TB_GETBUTTONTEXTW,
                Some(WPARAM(79)),
                Some(LPARAM(text.as_mut_ptr() as isize)),
            )
            .0;
            assert!(length >= 0);
            assert_eq!(String::from_utf16_lossy(&text[..length as usize]), "1 of 1");
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_has_grouped_dropdowns_and_searchable_hierarchy() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/nested/alpha.rs"), fixture("tests/beta.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let menu = GetMenu(frame);
            let popup = GetSubMenu(menu, 0);
            if popup.is_invalid() {
                return Err("File must open a real submenu, not invoke a top-level command".into());
            }

            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            SetWindowTextW(search, w!("beta")).map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let count = SendMessageW(tree, TVM_GETCOUNT, None, None).0;
            if count != 2 {
                return Err(format!(
                    "filtered hierarchy must contain tests + beta.rs, got {count}"
                ));
            }
            let root = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_ROOT as usize)),
                None,
            );
            let leaf = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CHILD as usize)),
                Some(LPARAM(root.0)),
            );
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(leaf.0)),
            );
            let status = GetDlgItem(Some(frame), 14).map_err(|e| e.to_string())?;
            let mut text = [0; 256];
            let n = GetWindowTextW(status, &mut text);
            if !String::from_utf16_lossy(&text[..n as usize]).contains("tests/beta.rs") {
                return Err(
                    "Selecting filtered beta.rs must update the selected-file status bar".into(),
                );
            }
            SetWindowTextW(search, w!("")).map_err(|e| e.to_string())?;
            let selected = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                None,
            );
            let mut item = TVITEMW {
                mask: TVIF_PARAM,
                hItem: HTREEITEM(selected.0),
                ..Default::default()
            };
            SendMessageW(
                tree,
                TVM_GETITEMW,
                None,
                Some(LPARAM(&mut item as *mut _ as isize)),
            );
            if item.lParam.0 != 1 {
                return Err("Clearing the filter must retain the exact selected file index".into());
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_uses_compact_tree_rows_and_bounded_source_picker() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let item_height = SendMessageW(tree, TVM_GETITEMHEIGHT, None, None).0.max(0);
            assert!(
                item_height <= 25,
                "navigation tree rows must stay compact: item_height={item_height}"
            );
            let combo = find_child(frame, w!("ComboBox"));
            if !combo.is_invalid() {
                let mut rect = RECT::default();
                GetWindowRect(combo, &mut rect).map_err(|e| e.to_string())?;
                assert!(
                    rect.bottom - rect.top <= 40,
                    "source picker must stay a compact control, height={}",
                    rect.bottom - rect.top
                );
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_uses_dark_tree_surface() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            if SendMessageW(tree, TVM_GETBKCOLOR, None, None).0 != 0x0022_1e1b {
                return Err("The navigation tree must use the approved slate surface".into());
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_groups_duplicate_paths_by_their_real_changelist() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run_captured(
        vec![fixture("src/shared.rs"), fixture("src/shared.rs")],
        vec![
            ("src/shared.rs".into(), "first".into()),
            ("src/shared.rs".into(), "second".into()),
        ],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            SetWindowTextW(search, w!("second")).map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            assert_eq!(SendMessageW(tree, TVM_GETCOUNT, None, None).0, 3);
            let mut item = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_ROOT as usize)),
                None,
            );
            for _ in 0..2 {
                item = SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_CHILD as usize)),
                    Some(LPARAM(item.0)),
                );
            }
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(item.0)),
            );
            SetWindowTextW(search, w!("")).map_err(|e| e.to_string())?;
            let selected = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                None,
            );
            let mut leaf = TVITEMW {
                mask: TVIF_PARAM,
                hItem: HTREEITEM(selected.0),
                ..Default::default()
            };
            SendMessageW(
                tree,
                TVM_GETITEMW,
                None,
                Some(LPARAM(&mut leaf as *mut _ as isize)),
            );
            assert_eq!(
                leaf.lParam.0, 1,
                "identical paths in different changelists keep the selected inventory identity"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_theme_switch_changes_the_real_tree_palette() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            assert_eq!(
                SendMessageW(tree, TVM_GETBKCOLOR, None, None).0,
                0x00f8_f7f6,
                "light theme must update the actual native navigation surface"
            );
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            assert_eq!(
                SendMessageW(tree, TVM_GETBKCOLOR, None, None).0,
                0x0022_1e1b,
                "second activation restores the approved dark palette"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_refresh_and_source_controls_keep_filtered_identity() {
    use soda_ui_contract::ViewerAdopt;
    use soda_windows::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let beta = ("tests/beta.rs".to_owned(), "navigation".to_owned());
    let alpha = ("src/alpha.rs".to_owned(), "shell".to_owned());
    let oid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
    let sources = vec![soda_windows::NativeSourceEntry::new(
        oid.clone(),
        "Accepted history",
    )];
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(beta.clone()),
        file_identities: vec![alpha.clone(), beta.clone()],
        sources: sources.clone(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")], 1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).map_err(|e| e.to_string())?;
            SetWindowTextW(GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?, w!("beta")).map_err(|e| e.to_string())?;
            let source = GetDlgItem(Some(frame), 24).map_err(|e| e.to_string())?;
            assert!(IsWindowVisible(source).as_bool(), "multiple real sources keep their source picker trigger");
            assert_eq!(probe_pane_text(frame, 3).lines().count(), 2);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(66)), None);
            assert!(matches!(received.try_recv().unwrap(), SourceLiveCommand::Refresh));
            let refresh = SourceViewerAdopt {
                actions_enabled: false, navigation_row: None, merge_files: Vec::new(), merge_transaction: None, inline_notes: Default::default(),
                adopt: ViewerAdopt {
                    generation: 2, loading: false, error: None,
                    files: vec![fixture("tests/beta.rs"), fixture("src/alpha.rs")], selected: 0,
                    destination_line: None, navigation_command_id: None,
                    active_file_identity: Some(beta), file_identities: vec![
                        ("tests/beta.rs".into(), "navigation".into()), alpha,
                    ],
                },
                sources, source_identity: SourceIdentity::WorkingSet, bound_oid: None, pending_oid: None,
                binding_revision: 2, inventory_revision: 2,
            };
            pending.lock().unwrap().push_back(refresh.clone());
            let ui_thread = soda_windows::current_ui_thread();
            soda_windows::wake_ui_thread(ui_thread)?;
            let handle = frame.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(handle as *mut _);
                let wait = |probe: &mut dyn FnMut() -> bool| {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !probe() {
                        assert!(Instant::now() < deadline, "native source state did not converge within the existing admission budget");
                        std::thread::yield_now();
                    }
                };
                let proof = std::panic::catch_unwind(|| {
                    let tree = find_child(frame, WC_TREEVIEWW);
                    wait(&mut || {
                        let selected = SendMessageW(tree, TVM_GETNEXTITEM, Some(WPARAM(TVGN_CARET as usize)), None);
                        let mut item = TVITEMW { mask: TVIF_PARAM, hItem: HTREEITEM(selected.0), ..Default::default() };
                        SendMessageW(tree, TVM_GETITEMW, None, Some(LPARAM(&mut item as *mut _ as isize)));
                        selected.0 != 0 && item.lParam.0 == 0
                    });
                    assert_eq!(SendMessageW(tree, TVM_GETCOUNT, None, None).0, 3, "refresh retains the active filter while the inventory reorders");
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(72)), None);
                    assert!(matches!(received.try_recv().unwrap(), SourceLiveCommand::RequestHistory { oid: requested, generation: 3, binding_revision: 2, inventory_revision: 2, source_identity: SourceIdentity::WorkingSet } if requested == oid));
                    let mut history = refresh;
                    history.source_identity = SourceIdentity::History { oid: oid.clone() };
                    history.bound_oid = Some(oid);
                    history.adopt.generation = 3;
                    history.binding_revision = 3;
                    history.inventory_revision = 3;
                    pending.lock().unwrap().push_back(history);
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    wait(&mut || {
                        // Source identity now occupies the source row below the Opened header.
                        let heading = GetDlgItem(Some(frame), 81).unwrap();
                        let mut label = [0; 256];
                        let count = GetWindowTextW(heading, &mut label);
                        String::from_utf16_lossy(&label[..count as usize]).contains("Accepted history")
                    });
                    assert_eq!(SendMessageW(tree, TVM_GETCOUNT, None, None).0, 3, "source adoption retains the active file filter");
                    SendMessageW(frame, WM_COMMAND, Some(WPARAM(71)), None);
                    assert!(matches!(received.try_recv().unwrap(), SourceLiveCommand::RestoreWorkingSet { generation: 4, binding_revision: 3, inventory_revision: 3, source_identity: SourceIdentity::History { .. } }));
                });
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                proof
            }));
            Ok(())
        },
        |_| Ok(()),
        runtime,
    ).unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

#[test]
fn native_shell_toolbar_items_use_the_full_compact_control_height() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut client = windows::Win32::Foundation::RECT::default();
            GetClientRect(toolbar, &mut client).map_err(|e| e.to_string())?;
            let mut button = windows::Win32::Foundation::RECT::default();
            assert_eq!(SendMessageW(toolbar, TB_GETITEMRECT, Some(WPARAM(0)), Some(LPARAM(&mut button as *mut _ as isize))).0, 1);
            assert_eq!(button.bottom - button.top, client.bottom - client.top, "native button geometry must fill the toolbar, leaving only the drawn segment padding");
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    ).unwrap();
}

#[test]
fn native_shell_dpi_resize_keeps_the_owned_controls_alive() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let mut rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(frame, &mut rect).map_err(|e| e.to_string())?;
            SendMessageW(
                frame,
                WM_DPICHANGED,
                Some(WPARAM(192 | (192 << 16))),
                Some(LPARAM(&rect as *const _ as isize)),
            );
            assert!(IsWindow(Some(frame)).as_bool());
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut button = windows::Win32::Foundation::RECT::default();
            assert_eq!(
                SendMessageW(
                    toolbar,
                    TB_GETITEMRECT,
                    Some(WPARAM(0)),
                    Some(LPARAM(&mut button as *mut _ as isize))
                )
                .0,
                1
            );
            assert!(
                button.bottom - button.top > 36,
                "DPI change scales the real toolbar control geometry"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_theme_switch_keeps_the_same_toolbar_geometry() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut initial = windows::Win32::Foundation::RECT::default();
            SendMessageW(
                toolbar,
                TB_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut initial as *mut _ as isize)),
            );
            for _ in 0..2 {
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
                let mut current = windows::Win32::Foundation::RECT::default();
                assert_eq!(
                    SendMessageW(
                        toolbar,
                        TB_GETITEMRECT,
                        Some(WPARAM(0)),
                        Some(LPARAM(&mut current as *mut _ as isize))
                    )
                    .0,
                    1
                );
                assert_eq!(
                    current, initial,
                    "both themes must retain the same measured segment geometry"
                );
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_read_only_source_label_has_measured_room() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let source = GetDlgItem(Some(frame), 81).map_err(|e| e.to_string())?;
            let mut text = [0u16; 128];
            let count = GetWindowTextW(source, &mut text);
            assert!(count > 0);
            assert_eq!(
                String::from_utf16_lossy(&text[..count as usize]),
                "Read-only snapshot",
                "the accessible label and drawn source state must agree"
            );
            assert!(IsWindowVisible(source).as_bool());
            let dc = GetDC(Some(source));
            let font = SendMessageW(source, WM_GETFONT, None, None);
            let previous = SelectObject(dc, HGDIOBJ(font.0 as *mut _));
            let mut measured = windows::Win32::Foundation::SIZE::default();
            GetTextExtentPoint32W(dc, &text[..count as usize], &mut measured)
                .ok()
                .map_err(|e| e.to_string())?;
            SelectObject(dc, previous);
            ReleaseDC(Some(source), dc);
            let mut bounds = windows::Win32::Foundation::RECT::default();
            GetClientRect(source, &mut bounds).map_err(|e| e.to_string())?;
            assert!(
                bounds.right - bounds.left >= measured.cx
                    && bounds.bottom - bounds.top >= measured.cy,
                "the read-only source label needs room for its actual text"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_navigation_stays_reachable_on_resize() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            for width in [960, 720] {
                MoveWindow(frame, 100, 100, width, 700, true).map_err(|e| e.to_string())?;
                let menu = GetMenu(frame);
                let mut bounds = windows::Win32::Foundation::RECT::default();
                let mut navigation_bounds = windows::Win32::Foundation::RECT::default();
                GetWindowRect(frame, &mut bounds).map_err(|e| e.to_string())?;
                GetMenuItemRect(Some(frame), menu, 3, &mut navigation_bounds)
                    .map_err(|e| e.to_string())?;
                assert!(
                    navigation_bounds.left >= bounds.left
                        && navigation_bounds.right <= bounds.right,
                    "Navigate must remain inside the frame at width {width}"
                );
                let navigation = GetSubMenu(menu, 3);
                let commands: Vec<_> = (0..GetMenuItemCount(Some(navigation)))
                    .map(|index| GetMenuItemID(navigation, index))
                    .collect();
                assert_eq!(
                    commands,
                    [2, 3, 7, 8, 71, 72],
                    "Navigate retains all real file, change and history commands"
                );
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_narrow_primary_and_overflow_controls_are_inside_the_client() {
    use windows::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(
        !previous.0.is_null(),
        "enter the viewer's physical DPI context"
    );
    let result = soda_windows::run(
        vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            MoveWindow(frame, 100, 100, 720, 700, true).map_err(|e| e.to_string())?;
            for theme in ["dark", "light"] {
                let mut client = windows::Win32::Foundation::RECT::default();
                GetClientRect(toolbar, &mut client).map_err(|e| e.to_string())?;
                let mut frame_bounds = windows::Win32::Foundation::RECT::default();
                let mut toolbar_bounds = windows::Win32::Foundation::RECT::default();
                GetWindowRect(frame, &mut frame_bounds).map_err(|e| e.to_string())?;
                GetWindowRect(toolbar, &mut toolbar_bounds).map_err(|e| e.to_string())?;
                assert!(
                    toolbar_bounds.left >= frame_bounds.left
                        && toolbar_bounds.right <= frame_bounds.right,
                    "the toolbar itself must be inside the actual {theme} frame: toolbar={toolbar_bounds:?}, frame={frame_bounds:?}, client={client:?}"
                );
                let mut commands = vec![62, 63, 64, 65, 73];
                if SendMessageW(toolbar, TB_GETSTATE, Some(WPARAM(7)), None).0
                    & TBSTATE_HIDDEN as isize
                    != 0
                {
                    commands.push(74);
                } else {
                    commands.extend([7, 79, 8]);
                }
                for command in commands {
                    let mut button = windows::Win32::Foundation::RECT::default();
                    assert_eq!(
                        SendMessageW(
                            toolbar,
                            TB_GETRECT,
                            Some(WPARAM(command)),
                            Some(LPARAM(&mut button as *mut _ as isize))
                        )
                        .0,
                        1
                    );
                    assert!(
                        button.right > button.left
                            && button.bottom > button.top
                            && button.left >= client.left
                            && button.top >= client.top
                            && button.right <= client.right
                            && button.bottom <= client.bottom,
                        "command {command} needs a real fully visible rectangle in {theme}: button={button:?}, client={client:?}"
                    );
                }
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            }
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    );
    let restored = unsafe { SetThreadDpiAwarenessContext(previous) };
    assert!(!restored.0.is_null(), "restore the test's DPI context");
    result.unwrap();
}

#[test]
fn native_shell_root_file_status_renders_and_retains_its_name() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let status = GetDlgItem(Some(frame), 14).map_err(|e| e.to_string())?;
            RedrawWindow(Some(status), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let mut text = [0; 256];
            let count = GetWindowTextW(status, &mut text);
            assert_eq!(
                String::from_utf16_lossy(&text[..count as usize])
                    .lines()
                    .last(),
                Some("1 file | Read-only snapshot | alpha.rs +1 -0 | Ln 25 | UTF-8")
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_clearing_search_restores_real_file_navigation() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let search = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            SetWindowTextW(search, w!("beta")).map_err(|e| e.to_string())?;
            let root = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_ROOT as usize)),
                None,
            );
            let leaf = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_CHILD as usize)),
                Some(LPARAM(root.0)),
            );
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(leaf.0)),
            );
            let clear = GetDlgItem(Some(frame), 88).unwrap_or_default();
            assert!(
                IsWindowVisible(clear).as_bool(),
                "nonempty search must expose the clear button"
            );
            let mut input_rect = windows::Win32::Foundation::RECT::default();
            let mut clear_rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(search, &mut input_rect).map_err(|e| e.to_string())?;
            GetWindowRect(clear, &mut clear_rect).map_err(|e| e.to_string())?;
            assert!(
                input_rect.right <= clear_rect.left,
                "native text must fit before the clear button"
            );
            let mut hit = windows::Win32::Foundation::POINT {
                x: (clear_rect.left + clear_rect.right) / 2,
                y: (clear_rect.top + clear_rect.bottom) / 2,
            };
            ScreenToClient(frame, &mut hit)
                .ok()
                .map_err(|e| e.to_string())?;
            assert_eq!(ChildWindowFromPoint(frame, hit), clear);
            RedrawWindow(Some(clear), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let colors = with_printed_window(
                clear,
                clear_rect.right - clear_rect.left,
                clear_rect.bottom - clear_rect.top,
                PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                |dc| {
                    let mut colors = std::collections::BTreeMap::new();
                    for y in 0..clear_rect.bottom - clear_rect.top {
                        for x in 0..clear_rect.right - clear_rect.left {
                            *colors.entry(GetPixel(dc, x, y).0).or_insert(0) += 1;
                        }
                    }
                    colors
                },
            )?;
            let red = colors.keys().any(|color| {
                (color & 0xff) > ((color >> 8) & 0xff) && (color & 0xff) > ((color >> 16) & 0xff)
            });
            assert!(red, "the clear button must paint its red X: {colors:?}");
            SendMessageW(clear, BM_CLICK, None, None);
            assert_eq!(GetWindowTextLengthW(search), 0);
            assert_eq!(
                windows::Win32::UI::Input::KeyboardAndMouse::GetFocus(),
                search
            );
            assert!(
                !IsWindowVisible(clear).as_bool(),
                "empty search must hide the clear action"
            );
            assert_eq!(
                SendMessageW(toolbar, TB_ISBUTTONENABLED, Some(WPARAM(2)), None).0
                    & TBSTATE_ENABLED as isize,
                TBSTATE_ENABLED as isize,
                "clearing search must re-enable the now-visible previous file"
            );
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(2)), None);
            let mut text = [0; 256];
            let count = GetWindowTextW(
                GetDlgItem(Some(frame), 14).map_err(|e| e.to_string())?,
                &mut text,
            );
            assert!(
                String::from_utf16_lossy(&text[..count as usize]).contains("src/alpha.rs +1 -0"),
                "clearing search and navigating back must select src/alpha.rs in the status bar"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn search_field_widening_leaves_no_stale_border_artifacts() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let search_field = GetDlgItem(Some(frame), 87).map_err(|e| e.to_string())?;
            let search_edit = GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?;
            let mut rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(frame, &mut rect).map_err(|e| e.to_string())?;
            for width in [960, 1180, 1360] {
                MoveWindow(frame, rect.left, rect.top, width, 760, true)
                    .map_err(|e| e.to_string())?;
                let _ = UpdateWindow(frame);
                let _ = UpdateWindow(search_field);
                let _ = UpdateWindow(search_edit);
            }
            let mut field_rect = windows::Win32::Foundation::RECT::default();
            let mut edit_rect = windows::Win32::Foundation::RECT::default();
            GetWindowRect(search_field, &mut field_rect).map_err(|e| e.to_string())?;
            GetWindowRect(search_edit, &mut edit_rect).map_err(|e| e.to_string())?;
            let width = field_rect.right - field_rect.left;
            let height = field_rect.bottom - field_rect.top;
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(search_field) as f32 / 96.0;
            let icon_right = (28.0 * dpi).round() as i32;
            let border_margin = (8.0 * dpi).round() as i32;
            let top_strip_y = ((edit_rect.top - field_rect.top) / 2).clamp(2, height - 3);
            let screen = GetDC(Some(search_field));
            let stray: Vec<(i32, u32)> = (icon_right..(width - border_margin).max(icon_right))
                .filter_map(|x| {
                    let pixel = GetPixel(screen, x, top_strip_y).0;
                    // Dark background is RGB(22, 25, 29) -> COLORREF 0x001d1916.
                    (pixel != 0x001d_1916).then_some((x, pixel))
                })
                .take(10)
                .collect();
            ReleaseDC(Some(search_field), screen);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())?;
            assert!(
                stray.is_empty(),
                "widening search_field left stale border pixels at y={top_strip_y}: {stray:#x?}"
            );
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn reviewed_button_is_checkbox_only_and_sidebar_autofits_filenames() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let measure_tree_width = |path: &str| -> (i32, i32, i32, i32, bool) {
        let mut out = (0, 0, 0, 0, false);
        soda_windows::run(
            vec![fixture(path)],
            || unsafe {
                let mut frame = HWND::default();
                EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                    .map_err(|e| e.to_string())?;
                let toolbar = find_child(frame, w!("ToolbarWindow32"));
                let tree = find_child(frame, WC_TREEVIEWW);
                let mut refresh_rect = windows::Win32::Foundation::RECT::default();
                let mut reviewed_rect = windows::Win32::Foundation::RECT::default();
                SendMessageW(
                    toolbar,
                    TB_GETRECT,
                    Some(WPARAM(66)),
                    Some(LPARAM(&mut refresh_rect as *mut _ as isize)),
                );
                SendMessageW(
                    toolbar,
                    TB_GETRECT,
                    Some(WPARAM(89)),
                    Some(LPARAM(&mut reviewed_rect as *mut _ as isize)),
                );
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(89)), None);
                RedrawWindow(Some(toolbar), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                    .ok()
                    .map_err(|e| e.to_string())?;
                let mut tb_client = windows::Win32::Foundation::RECT::default();
                GetClientRect(toolbar, &mut tb_client).map_err(|e| e.to_string())?;
                let has_green_box = with_printed_window(
                    toolbar,
                    tb_client.right,
                    tb_client.bottom,
                    PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                    |dc| {
                        let cx = (reviewed_rect.left + reviewed_rect.right) / 2;
                        let cy = (reviewed_rect.top + reviewed_rect.bottom) / 2;
                        (-6..=6).any(|dx| {
                            (-6..=6).any(|dy| GetPixel(dc, cx + dx, cy + dy).0 == 0x0050_b93f)
                        })
                    },
                )?;
                let mut frame_client = windows::Win32::Foundation::RECT::default();
                let mut tree_rect = windows::Win32::Foundation::RECT::default();
                GetClientRect(frame, &mut frame_client).map_err(|e| e.to_string())?;
                GetClientRect(tree, &mut tree_rect).map_err(|e| e.to_string())?;
                out = (
                    tree_rect.right - tree_rect.left,
                    frame_client.right - frame_client.left,
                    refresh_rect.right - refresh_rect.left,
                    reviewed_rect.right - reviewed_rect.left,
                    has_green_box,
                );
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
            },
            |_| Ok(()),
        )
        .unwrap();
        out
    };
    let (short_tree, _, refresh_w, reviewed_w, has_green) = measure_tree_width("src/a.rs");
    assert_eq!(
        reviewed_w, refresh_w,
        "Reviewed checkbox button must use icon-only square width without text label"
    );
    assert!(
        has_green,
        "Marked Reviewed checkbox button must render its centered green checkbox"
    );
    let (long_tree, long_frame, _, _, _) = measure_tree_width(
        "windows/tests/cases/very_long_descriptive_filename_for_autofit_check.rs",
    );
    assert!(
        long_tree > short_tree,
        "sidebar must autofit wider for longer nested filenames: long={long_tree}, short={short_tree}"
    );
    let (huge_tree, huge_frame, _, _, _) =
        measure_tree_width(&format!("windows/tests/cases/{}.rs", "x".repeat(120)));
    assert!(
        huge_tree <= (huge_frame as f32 * 0.45).round() as i32 + 2,
        "sidebar autofit must remain bounded to 45% of frame width: tree={huge_tree}, frame={huge_frame}"
    );
    assert!(
        long_tree <= (long_frame as f32 * 0.45).round() as i32 + 2,
        "long filename autofit must stay bounded: tree={long_tree}, frame={long_frame}"
    );
}

#[test]
fn refresh_restores_change_counter_after_same_file_reload() {
    use soda_ui_contract::ViewerAdopt;
    use soda_windows::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let alpha = ("src/alpha.rs".to_owned(), "default".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(alpha.clone()),
        file_identities: vec![alpha.clone()],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    let queue_check = pending.clone();
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let _ = windows::Win32::Graphics::Gdi::UpdateWindow(frame);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(66)), None);
            assert!(matches!(
                received.try_recv().unwrap(),
                SourceLiveCommand::Refresh
            ));
            let loading_adopt = SourceViewerAdopt {
                actions_enabled: false,
                navigation_row: None,
                merge_files: Vec::new(),
                merge_transaction: None,
                inline_notes: Default::default(),
                adopt: ViewerAdopt {
                    generation: 2,
                    loading: true,
                    error: None,
                    files: vec![fixture("src/alpha.rs")],
                    selected: 0,
                    destination_line: None,
                    navigation_command_id: None,
                    active_file_identity: Some(alpha.clone()),
                    file_identities: vec![alpha.clone()],
                },
                sources: Vec::new(),
                source_identity: SourceIdentity::WorkingSet,
                bound_oid: None,
                pending_oid: None,
                binding_revision: 1,
                inventory_revision: 1,
            };
            let loaded_adopt = SourceViewerAdopt {
                adopt: ViewerAdopt {
                    generation: 3,
                    loading: false,
                    ..loading_adopt.adopt.clone()
                },
                binding_revision: 2,
                inventory_revision: 2,
                ..loading_adopt.clone()
            };
            {
                let mut queue = pending.lock().unwrap();
                queue.push_back(loading_adopt);
                queue.push_back(loaded_adopt);
            }
            let ui_thread = soda_windows::current_ui_thread();
            soda_windows::wake_ui_thread(ui_thread)?;
            let handle = frame.0 as usize;
            let toolbar_handle = toolbar.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(handle as *mut _);
                let toolbar = HWND(toolbar_handle as *mut _);
                let proof = std::panic::catch_unwind(|| {
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while !queue_check.lock().unwrap().is_empty() && Instant::now() < deadline {
                        std::thread::yield_now();
                    }
                    let mut observed = String::new();
                    while Instant::now() < deadline {
                        let mut text = [0u16; 64];
                        let len = SendMessageW(
                            toolbar,
                            TB_GETBUTTONTEXTW,
                            Some(WPARAM(79)),
                            Some(LPARAM(text.as_mut_ptr() as isize)),
                        )
                        .0;
                        observed = if len <= 0 {
                            String::new()
                        } else {
                            String::from_utf16_lossy(&text[..len as usize])
                        };
                        if observed == "1 of 1" {
                            break;
                        }
                        std::thread::yield_now();
                    }
                    assert_eq!(
                        observed, "1 of 1",
                        "Refresh on the same file must restore the toolbar change count instead of sticking at 0 of 0"
                    );
                });
                let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
                proof.unwrap();
            }));
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap();
}

#[test]
fn action_and_blame_popups_float_without_shrinking_diff_pane_and_follow_theme() {
    use soda_ui_contract::{
        NativeActionContext, NativeActionResult, NativeContextAction, NativeContextView,
        NativeFileAction,
    };
    use soda_windows::{
        NativeActionReply, NativeContextReply, SourceIdentity, SourceLiveCommand, SourceRuntime,
    };
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::Win32::Graphics::Gdi::GetPixel;

    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let alpha = ("src/alpha.rs".to_owned(), "default".to_owned());
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending,
        active_file_identity: Some(alpha.clone()),
        file_identities: vec![alpha],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(
        vec![fixture("src/alpha.rs")],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let pane = find_child(frame, w!("SodaNativeDiffPane"));
            let mut baseline_pane = RECT::default();
            GetWindowRect(pane, &mut baseline_pane).map_err(|e| e.to_string())?;
            let ui_thread = soda_windows::current_ui_thread();
            let frame_addr = frame.0 as usize;
            let pane_addr = pane.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(frame_addr as *mut _);
                let pane = HWND(pane_addr as *mut _);
                let find_owned_by_class = |expected: &str| -> Option<HWND> {
                    struct Search<'a> {
                        owner: HWND,
                        expected: &'a str,
                        found: HWND,
                    }
                    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
                        let s = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
                        if GetWindow(hwnd, GW_OWNER).ok() == Some(s.owner)
                            && IsWindowVisible(hwnd).as_bool()
                        {
                            let mut buf = [0u16; 64];
                            let len = GetClassNameW(hwnd, &mut buf) as usize;
                            if String::from_utf16_lossy(&buf[..len]) == s.expected {
                                s.found = hwnd;
                                return false.into();
                            }
                        }
                        true.into()
                    }
                    let mut search = Search {
                        owner: frame,
                        expected,
                        found: HWND::default(),
                    };
                    let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut _ as isize));
                    (!search.found.is_invalid()).then_some(search.found)
                };
                let wait_until = |cond: &dyn Fn() -> bool, label: &str| {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !cond() {
                        assert!(Instant::now() < deadline, "timed out waiting for {label}");
                        std::thread::yield_now();
                    }
                };
                let proof = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // 1. Open Assign line action popup.
                    let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(15), LPARAM(0));
                    let SourceLiveCommand::FileAction {
                        owner,
                        action,
                        reply,
                        ..
                    } = received.recv_timeout(Duration::from_secs(5)).unwrap()
                    else {
                        panic!("expected AssignLine inspection command");
                    };
                    assert_eq!(action, NativeFileAction::Inspect);
                    let context = NativeActionContext {
                        revision: "rev-1".to_owned(),
                        file: "src/alpha.rs".to_owned(),
                        changelist: "default".to_owned(),
                        old_content: "old\n".to_owned(),
                        new_content: "new\n".to_owned(),
                        changelist_files: vec!["src/alpha.rs".to_owned()],
                        available_changelists: vec!["default".to_owned()],
                        assignable_files: vec![soda_ui_contract::NativeAssignableFile {
                            path: "src/alpha.rs".to_owned(),
                            changelist: "default".to_owned(),
                        }],
                        merge_references: Vec::new(),
                        merge_chunks: Vec::new(),
                        staged_conflict: None,
                        merge_transaction: None,
                    };
                    reply
                        .send(NativeActionReply {
                            owner,
                            result: NativeActionResult::Available(Box::new(context)),
                            inspection: true,
                        })
                        .unwrap();
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    wait_until(
                        &|| find_owned_by_class("SodaNativeActionDialogPopup").is_some(),
                        "visible ActionDialogPopup",
                    );
                    let action_popup =
                        find_owned_by_class("SodaNativeActionDialogPopup").unwrap();
                    let mut during_action_pane = RECT::default();
                    GetWindowRect(pane, &mut during_action_pane).unwrap();
                    assert_eq!(
                        during_action_pane, baseline_pane,
                        "ActionDialogPopup must float without shrinking or shifting the diff pane"
                    );

                    // Sample dark surface pixel, then toggle to light theme and confirm repaint.
                    let sample_surface = |popup: HWND| -> u32 {
                        let mut cr = RECT::default();
                        GetClientRect(popup, &mut cr).unwrap();
                        with_printed_window(
                            popup,
                            cr.right.max(20),
                            cr.bottom.max(20),
                            PW_CLIENTONLY | PW_RENDERFULLCONTENT,
                            |dc| GetPixel(dc, 8, cr.bottom - 8).0,
                        )
                        .unwrap()
                    };
                    let dark_px = sample_surface(action_popup);
                    let dark_r = dark_px & 0xFF;
                    assert!(
                        dark_r < 80,
                        "action popup surface must paint dark in dark theme (got {dark_px:#08x})"
                    );
                    let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(73), LPARAM(0));
                    wait_until(
                        &|| (sample_surface(action_popup) & 0xFF) > 200,
                        "light-themed ActionDialogPopup repaint",
                    );

                    // Dismiss via Cancel (Esc path) and confirm popup hides.
                    let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(11), LPARAM(0));
                    wait_until(
                        &|| find_owned_by_class("SodaNativeActionDialogPopup").is_none(),
                        "hidden ActionDialogPopup",
                    );

                    // 2. Open Blame old floating popup.
                    let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(41), LPARAM(0));
                    let SourceLiveCommand::ReviewContext {
                        owner,
                        action,
                        reply,
                    } = received.recv_timeout(Duration::from_secs(5)).unwrap()
                    else {
                        panic!("expected Blame ReviewContext command");
                    };
                    assert_eq!(action, NativeContextAction::Blame { old: true });
                    let blame_text = concat!(
                        "Blame old \u{2014} src/alpha.rs [default]\r\n",
                        "1: old\r\n",
                        "1111111222222233333334444444555555566666 Alice <a@x.test> 2026-01-01 Init\r\n",
                    );
                    reply
                        .send(NativeContextReply {
                            owner,
                            result: Ok(NativeContextView {
                                text: blame_text.to_owned(),
                                threads: Vec::new(),
                                clipboard_text: None,
                                inline_threads: Vec::new(),
                                open_note_count: 0,
                                file_open_counts: Vec::new(),
                            }),
                            mutation: false,
                            applied: false,
                            composer: false,
                        })
                        .unwrap();
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    wait_until(
                        &|| find_owned_by_class("SodaNativeBlameDialogPopup").is_some(),
                        "visible BlameDialogPopup",
                    );
                    let blame_popup =
                        find_owned_by_class("SodaNativeBlameDialogPopup").unwrap();
                    let mut during_blame_pane = RECT::default();
                    GetWindowRect(pane, &mut during_blame_pane).unwrap();
                    assert_eq!(
                        during_blame_pane, baseline_pane,
                        "BlameDialogPopup must float without shrinking or shifting the diff pane"
                    );
                    wait_until(
                        &|| (sample_surface(blame_popup) & 0xFF) > 200,
                        "light-themed BlameDialogPopup paint",
                    );
                    let _ = PostMessageW(Some(frame), WM_COMMAND, WPARAM(45), LPARAM(0));
                    wait_until(
                        &|| find_owned_by_class("SodaNativeBlameDialogPopup").is_none(),
                        "hidden BlameDialogPopup",
                    );
                }));
                let _ = PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0));
                proof.unwrap();
            }));
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap();
}

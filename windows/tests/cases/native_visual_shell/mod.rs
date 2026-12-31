#![cfg(windows)]

use crate::test_resource;
use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub(super) const PW_CLIENTONLY: u32 = 1;
pub(super) const PW_RENDERFULLCONTENT: u32 = 2;

pub(super) struct ThreadDpi(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

impl ThreadDpi {
    fn per_monitor_v2() -> Self {
        let previous = unsafe {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            )
        };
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
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(self.0);
        }
    }
}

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

unsafe fn probe_pane_text(frame: HWND, kind: usize) -> String {
    let pane = find_child(frame, w!("SodaNativeDiffPane"));
    assert!(!pane.is_invalid(), "native diff pane must exist for probe");
    soda_native_test_support::probe_pane_text(pane, kind)
        .expect("pane probe response must be returned")
}

#[test]
pub(super) fn history_source_combo_is_vertically_aligned_with_change_caption() {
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
pub(super) fn native_shell_command_dispatch_obeys_loading_and_restores_source_actions() {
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
                    // The pane shows the selected source before its data arrives, so its text does
                    // not prove the adoption. The commands go off and on only when data is adopted.
                    for loading in [true, false] {
                        ready.adopt.loading = loading;
                        pending.lock().unwrap().push_back(ready.clone());
                        soda_windows::wake_ui_thread(ui_thread).unwrap();
                        wait(!loading);
                    }
                    let current_source = probe_pane_text(frame, 4);
                    assert!(
                        current_source.starts_with(&second[..8]),
                        "the accepted history is selected, got {current_source:?}"
                    );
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

pub(super) fn fixture(path: &str) -> TextFile {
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
pub(super) fn reference_context_band_has_document_padding_and_the_reference_height() {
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
pub(super) fn reference_source_scrollbar_uses_the_same_native_dark_theme_as_the_tree() {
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
pub(super) fn compact_layout_omits_header_and_column_bars() {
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
pub(super) fn reference_live_tree_has_the_verified_repository_root() {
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
pub(super) fn reference_menu_order_includes_a_real_help_menu() {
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
pub(super) fn reference_window_uses_the_blue_sd_application_badge() {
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
pub(super) fn reference_source_picker_has_its_caption_and_tree_fills_to_status() {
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
pub(super) fn approved_layout_aligns_headers_above_compact_toolbar() {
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
pub(super) fn approved_toolbar_matches_the_sketch_command_order() {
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
pub(super) fn approved_toolbar_segments_have_connected_edges() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let _dpi = ThreadDpi::per_monitor_v2();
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
pub(super) fn approved_tree_rows_use_the_sidebar_surface_and_selection_text() {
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
pub(super) fn reference_tree_reserves_a_clean_monospace_status_cell_for_long_names() {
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
pub(super) fn reference_toolbar_groups_have_flat_gaps_in_both_themes() {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let _dpi = ThreadDpi::per_monitor_v2();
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
pub(super) fn reference_live_search_repaint_replaces_the_previous_control_background() {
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
pub(super) fn reference_live_source_picker_uses_light_grey_with_dark_text_in_dark_mode() {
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

mod part2;
mod part3;

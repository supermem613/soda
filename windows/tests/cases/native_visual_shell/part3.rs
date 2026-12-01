use super::*;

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
    let (adopt_tx, adopt_rx) = mpsc::channel::<()>();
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
                    adopt_rx
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .expect("STA must process generation 3 loaded adopt");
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
        move |line| {
            if line.contains("stage=adopt ") && line.contains("generation=3 ") {
                let _ = adopt_tx.send(());
            }
            Ok(())
        },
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

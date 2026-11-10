#![cfg(windows)]

#[path = "support/test_resource.rs"]
mod test_resource;

use soda_ui_contract::{DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[test]
fn native_shell_command_dispatch_obeys_loading_and_restores_source_actions() {
    use soda_ui_contract::ViewerAdopt;
    use soda_windows_ui::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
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
        (first.clone(), "First".into()),
        (second.clone(), "Second".into()),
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
    soda_windows_ui::run_live_sources(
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
            let ui_thread = soda_windows_ui::current_ui_thread();
            soda_windows_ui::wake_ui_thread(ui_thread)?;
            let handle = frame.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(handle as *mut _);
                let proof = std::panic::catch_unwind(|| {
                    let toolbar = find_child(frame, w!("ToolbarWindow32"));
                    let combo = find_child(frame, w!("ComboBox"));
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
                            std::thread::sleep(Duration::from_millis(20));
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
                    assert_eq!(
                        SendMessageW(combo, CB_GETCURSEL, None, None).0,
                        1,
                        "disabled source commands preserve the accepted history selection"
                    );
                    let mut ready = loading;
                    ready.adopt.loading = false;
                    pending.lock().unwrap().push_back(ready.clone());
                    soda_windows_ui::wake_ui_thread(ui_thread).unwrap();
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
                    soda_windows_ui::wake_ui_thread(ui_thread).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while SendMessageW(combo, CB_GETCURSEL, None, None).0 != 2 {
                        assert!(
                            Instant::now() < deadline,
                            "accepted history did not converge"
                        );
                        std::thread::sleep(Duration::from_millis(20));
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
fn native_shell_has_grouped_dropdowns_and_searchable_hierarchy() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows_ui::run(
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
            let header = GetDlgItem(Some(frame), 61).map_err(|e| e.to_string())?;
            let mut text = [0; 256];
            let n = GetWindowTextW(header, &mut text);
            if !String::from_utf16_lossy(&text[..n as usize]).contains("tests/beta.rs") {
                return Err(
                    "Selecting filtered beta.rs must update the selected-file header".into(),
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
fn native_shell_uses_dark_tree_surface() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows_ui::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            if SendMessageW(tree, TVM_GETBKCOLOR, None, None).0 != 0 {
                return Err("The navigation tree must use the reference near-black surface".into());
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
    soda_windows_ui::run_captured(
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
    soda_windows_ui::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let tree = find_child(frame, WC_TREEVIEWW);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            assert_eq!(
                SendMessageW(tree, TVM_GETBKCOLOR, None, None).0,
                0x00ff_ffff,
                "light theme must update the actual native navigation surface"
            );
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(73)), None);
            assert_eq!(
                SendMessageW(tree, TVM_GETBKCOLOR, None, None).0,
                0,
                "second activation restores the reference dark palette"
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
    use soda_windows_ui::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
    use std::collections::VecDeque;
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::{Duration, Instant};
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let beta = ("tests/beta.rs".to_owned(), "navigation".to_owned());
    let alpha = ("src/alpha.rs".to_owned(), "shell".to_owned());
    let oid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned();
    let sources = vec![(oid.clone(), "Accepted history".to_owned())];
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
    soda_windows_ui::run_live_sources(
        vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")], 1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).map_err(|e| e.to_string())?;
            SetWindowTextW(GetDlgItem(Some(frame), 60).map_err(|e| e.to_string())?, w!("beta")).map_err(|e| e.to_string())?;
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(66)), None);
            assert!(matches!(received.try_recv().unwrap(), SourceLiveCommand::Refresh));
            let refresh = SourceViewerAdopt {
                actions_enabled: false, navigation_row: None, merge_files: Vec::new(),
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
            let ui_thread = soda_windows_ui::current_ui_thread();
            soda_windows_ui::wake_ui_thread(ui_thread)?;
            let handle = frame.0 as usize;
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(handle as *mut _);
                let wait = |probe: &mut dyn FnMut() -> bool| {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !probe() {
                        assert!(Instant::now() < deadline, "native source state did not converge within the existing admission budget");
                        std::thread::sleep(Duration::from_millis(20));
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
                    soda_windows_ui::wake_ui_thread(ui_thread).unwrap();
                    wait(&mut || {
                        let heading = GetDlgItem(Some(frame), 69).unwrap();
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
    soda_windows_ui::run(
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
    soda_windows_ui::run(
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
    soda_windows_ui::run(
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
fn native_shell_offline_label_has_measured_room() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows_ui::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let toolbar = find_child(frame, w!("ToolbarWindow32"));
            let mut text = [0u16; 128];
            let count = SendMessageW(
                toolbar,
                TB_GETBUTTONTEXTW,
                Some(WPARAM(67)),
                Some(LPARAM(text.as_mut_ptr() as isize)),
            )
            .0;
            assert!(count > 0);
            assert_eq!(
                String::from_utf16_lossy(&text[..count as usize]),
                "Offline",
                "the accessible label and drawn source state must agree"
            );
            let dc = GetDC(Some(toolbar));
            let font = SendMessageW(toolbar, WM_GETFONT, None, None);
            let previous = SelectObject(dc, HGDIOBJ(font.0 as *mut _));
            let mut measured = windows::Win32::Foundation::SIZE::default();
            GetTextExtentPoint32W(dc, &text[..count as usize], &mut measured)
                .ok()
                .map_err(|e| e.to_string())?;
            SelectObject(dc, previous);
            ReleaseDC(Some(toolbar), dc);
            let mut button = windows::Win32::Foundation::RECT::default();
            assert_eq!(
                SendMessageW(
                    toolbar,
                    TB_GETRECT,
                    Some(WPARAM(67)),
                    Some(LPARAM(&mut button as *mut _ as isize))
                )
                .0,
                1
            );
            assert!(
                button.right - button.left > measured.cx,
                "the actual Offline label needs space inside its button"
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
    soda_windows_ui::run(vec![fixture("src/alpha.rs"), fixture("tests/beta.rs")], || unsafe {
        let mut frame = HWND::default();
        EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).map_err(|e| e.to_string())?;
        let toolbar = find_child(frame, w!("ToolbarWindow32"));
        for width in [960, 720] {
            MoveWindow(frame, 100, 100, width, 700, true).map_err(|e| e.to_string())?;
            let mut client = windows::Win32::Foundation::RECT::default();
            GetClientRect(toolbar, &mut client).map_err(|e| e.to_string())?;
            let hidden = SendMessageW(toolbar, TB_GETSTATE, Some(WPARAM(72)), None).0 & TBSTATE_HIDDEN as isize != 0;
            let command = if hidden { 74 } else { 72 };
            let mut last = windows::Win32::Foundation::RECT::default();
            assert_eq!(SendMessageW(toolbar, TB_GETRECT, Some(WPARAM(command)), Some(LPARAM(&mut last as *mut _ as isize))).0, 1);
            assert!(last.left >= client.left && last.right <= client.right, "navigation or its real menu overflow must fit at width {width}: item={last:?}, client={client:?}");
            assert!(GetMenuItemCount(Some(GetSubMenu(GetMenu(frame), 3))) >= 6, "the navigation dropdown retains every command");
        }
        PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
    }, |_| Ok(())).unwrap();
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
    let result = soda_windows_ui::run(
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
                let mut commands = vec![62, 63, 64, 65, 66, 67, 73];
                if SendMessageW(toolbar, TB_GETSTATE, Some(WPARAM(72)), None).0
                    & TBSTATE_HIDDEN as isize
                    != 0
                {
                    commands.push(74);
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
fn native_shell_root_file_header_renders_and_retains_its_name() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows_ui::run(
        vec![fixture("alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let header = GetDlgItem(Some(frame), 61).map_err(|e| e.to_string())?;
            RedrawWindow(Some(header), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                .ok()
                .map_err(|e| e.to_string())?;
            let mut text = [0; 128];
            let count = GetWindowTextW(header, &mut text);
            assert_eq!(
                String::from_utf16_lossy(&text[..count as usize]),
                "alpha.rs\nRead-only diff"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn native_shell_clearing_search_restores_real_file_navigation() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows_ui::run(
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
            SetWindowTextW(search, w!("")).map_err(|e| e.to_string())?;
            assert_eq!(
                SendMessageW(toolbar, TB_ISBUTTONENABLED, Some(WPARAM(2)), None).0
                    & TBSTATE_ENABLED as isize,
                TBSTATE_ENABLED as isize,
                "clearing search must re-enable the now-visible previous file"
            );
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(2)), None);
            let mut text = [0; 128];
            let count = GetWindowTextW(
                GetDlgItem(Some(frame), 61).map_err(|e| e.to_string())?,
                &mut text,
            );
            assert_eq!(
                String::from_utf16_lossy(&text[..count as usize]),
                "src/alpha.rs\nRead-only diff"
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#![cfg(windows)]

use crate::test_resource;
use soda_ui_contract::{
    DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset, ViewerAdopt,
};
use soda_windows::{SourceIdentity, SourceLiveCommand, SourceRuntime, SourceViewerAdopt};
use std::collections::VecDeque;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;

fn fixture(index: usize) -> TextFile {
    let text = format!("pub fn file_{index}() {{}}\n");
    TextFile {
        path: format!("src/file_{index:03}.rs"),
        status: None,
        notice: None,
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(text.clone()),
        rows: vec![DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(SourceLine {
                number: 1,
                start: Utf8Offset(0),
                end: Utf8Offset(text.len()),
            }),
        }],
    }
}

unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> BOOL {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let mut name = [0; 64];
        let len = GetClassNameW(hwnd, &mut name);
        if pid == std::process::id()
            && String::from_utf16_lossy(&name[..len as usize]) == "SodaNativeReview"
        {
            *(data.0 as *mut HWND) = hwnd;
        }
    }
    true.into()
}

unsafe fn text(hwnd: HWND) -> String {
    unsafe {
        let mut value = vec![0; GetWindowTextLengthW(hwnd) as usize + 1];
        let count = GetWindowTextW(hwnd, &mut value);
        String::from_utf16_lossy(&value[..count as usize])
    }
}

unsafe fn child(frame: HWND, class: &str) -> HWND {
    unsafe {
        let mut hwnd = GetWindow(frame, GW_CHILD).unwrap();
        loop {
            let mut name = [0; 64];
            let len = GetClassNameW(hwnd, &mut name);
            if String::from_utf16_lossy(&name[..len as usize]) == class {
                return hwnd;
            }
            hwnd = GetWindow(hwnd, GW_HWNDNEXT).expect("expected native child");
        }
    }
}

fn wait_for(mut ready: impl FnMut() -> bool) {
    // Reuse the inherited native adoption watchdog and polling interval.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "native adoption did not converge"
        );
        std::thread::yield_now();
    }
}

struct NativeControlsContext {
    handle: *mut std::ffi::c_void,
    cookie: usize,
}

#[repr(C)]
struct ActivationContext {
    size: u32,
    flags: u32,
    source: *const u16,
    architecture: u16,
    language: u16,
    directory: *const u16,
    resource: *const u16,
    application: *const u16,
    module: *mut std::ffi::c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn CreateActCtxW(context: *const ActivationContext) -> *mut std::ffi::c_void;
    fn ActivateActCtx(handle: *mut std::ffi::c_void, cookie: *mut usize) -> i32;
    fn DeactivateActCtx(flags: u32, cookie: usize) -> i32;
    fn ReleaseActCtx(handle: *mut std::ffi::c_void);
}

impl NativeControlsContext {
    fn activate() -> Self {
        use std::os::windows::ffi::OsStrExt;
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("resources")
            .join("sd.manifest");
        let source: Vec<_> = manifest.as_os_str().encode_wide().chain([0]).collect();
        let context = ActivationContext {
            size: std::mem::size_of::<ActivationContext>() as u32,
            flags: 0,
            source: source.as_ptr(),
            architecture: 0,
            language: 0,
            directory: std::ptr::null(),
            resource: std::ptr::null(),
            application: std::ptr::null(),
            module: std::ptr::null_mut(),
        };
        // SAFETY: The documented ACTCTXW layout and source buffer live through creation.
        // Match the normal executable's existing Common Controls v6 manifest in this test host.
        unsafe {
            let handle = CreateActCtxW(&context);
            assert_ne!(
                handle as isize,
                -1,
                "{}",
                windows::core::Error::from_thread()
            );
            let mut cookie = 0;
            if ActivateActCtx(handle, &mut cookie) == 0 {
                ReleaseActCtx(handle);
                panic!(
                    "native fixture activation failed: {}",
                    windows::core::Error::from_thread()
                );
            }
            Self { handle, cookie }
        }
    }
}

impl Drop for NativeControlsContext {
    fn drop(&mut self) {
        // SAFETY: This test thread owns the active context and releases it after native teardown.
        unsafe {
            let result = DeactivateActCtx(0, self.cookie);
            ReleaseActCtx(self.handle);
            assert_ne!(result, 0, "native fixture deactivation failed");
        }
    }
}

#[test]
fn visible_file_selection_retains_tree_items_viewport_and_collapsed_folders() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    // Match the real review's measured 64-record inventory, not an artificial workload cap.
    let mut files: Vec<_> = (0..64).map(fixture).collect();
    files.push(TextFile {
        path: "other/closed.rs".into(),
        ..fixture(64)
    });
    let identities: Vec<_> = files
        .iter()
        .map(|file| (file.path.clone(), "default".into()))
        .collect();
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identities[0].clone()),
        file_identities: identities.clone(),
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let (observed, observations) = mpsc::channel::<String>();
    let mut observer = None;
    soda_windows::run_live_sources(
        files.clone(),
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let frame = frame.0 as usize;
            let ui_thread = soda_windows::current_ui_thread();
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(frame as *mut _);
                let result = std::panic::catch_unwind(|| {
                    let tree = child(frame, "SysTreeView32");
                    let folder = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_ROOT as usize)),
                        None,
                    )
                    .0;
                    let other = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_NEXT as usize)),
                        Some(LPARAM(folder)),
                    )
                    .0;
                    SendMessageW(
                        tree,
                        TVM_EXPAND,
                        Some(WPARAM(TVE_COLLAPSE.0 as usize)),
                        Some(LPARAM(other)),
                    );
                    let collapsed_state = SendMessageW(
                        tree,
                        TVM_GETITEMSTATE,
                        Some(WPARAM(other as usize)),
                        Some(LPARAM(TVIS_EXPANDED.0 as isize)),
                    )
                    .0;
                    let mut leaf = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_CHILD as usize)),
                        Some(LPARAM(folder)),
                    )
                    .0;
                    let mut leaves = Vec::new();
                    while leaf != 0 {
                        leaves.push(leaf);
                        leaf = SendMessageW(
                            tree,
                            TVM_GETNEXTITEM,
                            Some(WPARAM(TVGN_NEXT as usize)),
                            Some(LPARAM(leaf)),
                        )
                        .0;
                    }
                    SendMessageW(
                        tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                        Some(LPARAM(leaves[40])),
                    );
                    SendMessageW(
                        tree,
                        TVM_SELECTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        Some(LPARAM(leaves[41])),
                    );
                    let SourceLiveCommand::Select {
                        index, generation, ..
                    } = received.recv_timeout(Duration::from_secs(10)).unwrap()
                    else {
                        panic!("selection must reach the existing source actor");
                    };
                    let top = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                        None,
                    )
                    .0;
                    let mut before = RECT::default();
                    *(&mut before as *mut RECT as *mut isize) = top;
                    assert_ne!(
                        SendMessageW(
                            tree,
                            TVM_GETITEMRECT,
                            Some(WPARAM(0)),
                            Some(LPARAM(&mut before as *mut _ as isize))
                        )
                        .0,
                        0
                    );
                    pending.lock().unwrap().push_back(SourceViewerAdopt {
                        actions_enabled: true,
                        navigation_row: None,
                        merge_files: Vec::new(),
                        merge_transaction: None,
                        inline_notes: Default::default(),
                        adopt: ViewerAdopt {
                            generation,
                            loading: false,
                            error: None,
                            files,
                            selected: index,
                            destination_line: None,
                            navigation_command_id: None,
                            active_file_identity: Some(identities[index].clone()),
                            file_identities: identities,
                        },
                        sources: Vec::new(),
                        source_identity: SourceIdentity::WorkingSet,
                        bound_oid: None,
                        pending_oid: None,
                        binding_revision: 1,
                        inventory_revision: 1,
                    });
                    soda_windows::wake_ui_thread(ui_thread).unwrap();
                    loop {
                        let line = observations.recv_timeout(Duration::from_secs(10)).unwrap();
                        if line.contains("stage=replace-presentation")
                            && line.contains(&format!("generation={generation}"))
                        {
                            break;
                        }
                    }
                    wait_for(|| text(GetDlgItem(Some(frame), 14).unwrap()).contains("file_041.rs"));
                    let after_top = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                        None,
                    )
                    .0;
                    assert_eq!(
                        after_top, top,
                        "same-inventory body adoption must keep the exact top-visible item"
                    );
                    let mut after = RECT::default();
                    *(&mut after as *mut RECT as *mut isize) = after_top;
                    SendMessageW(
                        tree,
                        TVM_GETITEMRECT,
                        Some(WPARAM(0)),
                        Some(LPARAM(&mut after as *mut _ as isize)),
                    );
                    assert_eq!(
                        after.top, before.top,
                        "keep the visible item's pixel offset"
                    );
                    assert_eq!(
                        SendMessageW(
                            tree,
                            TVM_GETNEXTITEM,
                            Some(WPARAM(TVGN_CARET as usize)),
                            None
                        )
                        .0,
                        leaves[41]
                    );
                    assert_eq!(
                        SendMessageW(
                            tree,
                            TVM_GETITEMSTATE,
                            Some(WPARAM(other as usize)),
                            Some(LPARAM(TVIS_EXPANDED.0 as isize))
                        )
                        .0,
                        collapsed_state,
                        "keep the folder's exact collapsed state"
                    );
                });
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                result
            }));
            Ok(())
        },
        move |line| {
            observed.send(line.to_owned()).unwrap();
            Ok(())
        },
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

#[test]
fn normal_source_open_publishes_ready_status_instead_of_action_placeholder() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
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
    let mut status = String::new();
    soda_windows::run_live_sources(
        vec![file],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            status = text(GetDlgItem(Some(frame), 14).unwrap());
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    assert_eq!(
        status.lines().next(),
        Some("Ready"),
        "normal source opening must publish its actual state"
    );
}

#[test]
fn captured_visible_selection_keeps_the_exact_sidebar_viewport() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let files: Vec<_> = (0..64).map(fixture).collect();
    let identities = files
        .iter()
        .map(|file| (file.path.clone(), "default".into()))
        .collect();
    soda_windows::run_captured(
        files,
        identities,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let tree = child(frame, "SysTreeView32");
            let mut leaf = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_ROOT as usize)),
                None,
            )
            .0;
            let mut leaves = Vec::new();
            while leaf != 0 {
                let mut item = TVITEMW {
                    mask: TVIF_PARAM,
                    hItem: HTREEITEM(leaf),
                    ..Default::default()
                };
                SendMessageW(
                    tree,
                    TVM_GETITEMW,
                    None,
                    Some(LPARAM(&mut item as *mut _ as isize)),
                );
                if item.lParam.0 >= 0 {
                    leaves.push(leaf);
                }
                leaf = SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_NEXTVISIBLE as usize)),
                    Some(LPARAM(leaf)),
                )
                .0;
            }
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                Some(LPARAM(leaves[40])),
            );
            let top = SendMessageW(
                tree,
                TVM_GETNEXTITEM,
                Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                None,
            )
            .0;
            let mut before = RECT::default();
            *(&mut before as *mut RECT as *mut isize) = top;
            SendMessageW(
                tree,
                TVM_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut before as *mut _ as isize)),
            );
            SendMessageW(
                tree,
                TVM_SELECTITEM,
                Some(WPARAM(TVGN_CARET as usize)),
                Some(LPARAM(leaves[41])),
            );
            assert!(text(GetDlgItem(Some(frame), 14).unwrap()).contains("file_041.rs"));
            assert_eq!(
                SendMessageW(
                    tree,
                    TVM_GETNEXTITEM,
                    Some(WPARAM(TVGN_FIRSTVISIBLE as usize)),
                    None
                )
                .0,
                top
            );
            let mut after = RECT::default();
            *(&mut after as *mut RECT as *mut isize) = top;
            SendMessageW(
                tree,
                TVM_GETITEMRECT,
                Some(WPARAM(0)),
                Some(LPARAM(&mut after as *mut _ as isize)),
            );
            assert_eq!(after.top, before.top);
            assert_eq!(
                text(GetDlgItem(Some(frame), 14).unwrap()).lines().next(),
                Some("Read-only")
            );
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
}

#[test]
fn owner_drawn_menu_mnemonics_return_the_enabled_item() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut bar_result = 0;
    let mut popup_result = 0;
    let mut popup_command = 0;
    soda_windows::run_captured(
        vec![fixture(0)],
        vec![("src/file_000.rs".into(), "default".into())],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let bar = GetMenu(frame);
            bar_result = SendMessageW(
                frame,
                WM_MENUCHAR,
                Some(WPARAM('f' as usize)),
                Some(LPARAM(bar.0 as isize)),
            )
            .0;
            let view = GetSubMenu(bar, 2);
            popup_result = SendMessageW(
                frame,
                WM_MENUCHAR,
                Some(WPARAM('a' as usize)),
                Some(LPARAM(view.0 as isize)),
            )
            .0;
            popup_command = GetMenuItemID(view, (popup_result & 0xffff) as i32);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        bar_result,
        (MNC_EXECUTE << 16) as isize,
        "File mnemonic opens its native popup"
    );
    assert_eq!(
        popup_result >> 16,
        MNC_EXECUTE as isize,
        "All lines mnemonic executes its enabled command"
    );
    assert_eq!(
        popup_command, 63,
        "All lines mnemonic selects its enabled command"
    );
}

#[test]
fn action_prompt_and_result_keep_their_real_controls_and_actor_owner() {
    use soda_ui_contract::{NativeActionContext, NativeActionResult, NativeFileAction};
    use soda_windows::NativeActionReply;
    use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let _controls = NativeControlsContext::activate();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
    let (commands, received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity.clone()],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(vec![file.clone()], 1, || unsafe {
        let mut frame = HWND::default();
        EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
        MoveWindow(frame, 0, 0, 720, 800, true).unwrap();
        let frame = frame.0 as usize;
        let ui_thread = soda_windows::current_ui_thread();
        observer = Some(std::thread::spawn(move || {
            let frame = HWND(frame as *mut _);
            let result = std::panic::catch_unwind(|| {
                pending.lock().unwrap().push_back(SourceViewerAdopt {
                    actions_enabled: true, navigation_row: None, merge_files: Vec::new(), merge_transaction: None, inline_notes: Default::default(),
                    adopt: ViewerAdopt {
                        generation: 2, loading: false, error: None, files: vec![file], selected: 0,
                        destination_line: None, navigation_command_id: None,
                        active_file_identity: Some(identity.clone()), file_identities: vec![identity],
                    },
                    sources: Vec::new(), source_identity: SourceIdentity::WorkingSet,
                    bound_oid: None, pending_oid: None, binding_revision: 1, inventory_revision: 1,
                });
                soda_windows::wake_ui_thread(ui_thread).unwrap();
                let actions = GetSubMenu(GetMenu(frame), 4);
                wait_for(|| GetMenuState(actions, 13, MF_BYCOMMAND) & MF_DISABLED.0 == MF_ENABLED.0);
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(13)), None);
                let (owner, reply) = loop {
                    let command = received.recv_timeout(Duration::from_secs(10)).unwrap();
                    let SourceLiveCommand::FileAction { owner, action: NativeFileAction::Inspect, reply, .. } = command else {
                        panic!("only an existing actor inspection is expected before confirmation");
                    };
                    if owner.generation == 2 {
                        break (owner, reply);
                    }

                    reply.send(NativeActionReply { owner, result: NativeActionResult::Refused("Earlier fixture owner retired.".into()), inspection: true }).unwrap();
                };
                let context = NativeActionContext {
                    revision: "fixture-revision".into(), file: owner.file.clone(), changelist: owner.changelist.clone(),
                    old_content: owner.old_content.clone(), new_content: owner.new_content.clone(),
                    changelist_files: vec![owner.file.clone()],
                    available_changelists: vec![owner.changelist.clone()],
                    assignable_files: vec![soda_ui_contract::NativeAssignableFile {
                        path: owner.file.clone(),
                        changelist: owner.changelist.clone(),
                    }],
                    merge_references: Vec::new(), merge_chunks: Vec::new(), staged_conflict: None, merge_transaction: None,
                };
                reply.send(NativeActionReply { owner: owner.clone(), result: NativeActionResult::Available(Box::new(context.clone())), inspection: true }).unwrap();
                soda_windows::wake_ui_thread(ui_thread).unwrap();
                let find_popup = || -> Option<HWND> {
                    struct Search {
                        owner: HWND,
                        found: HWND,
                    }
                    unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
                        let s = unsafe { &mut *(data.0 as *mut Search) };
                        if GetWindow(hwnd, GW_OWNER).ok() == Some(s.owner)
                            && IsWindowVisible(hwnd).as_bool()
                            && GetDlgItem(Some(hwnd), 10).is_ok()
                        {
                            s.found = hwnd;
                            return false.into();
                        }
                        true.into()
                    }
                    let mut search = Search { owner: frame, found: HWND::default() };
                    let _ = EnumWindows(Some(find), LPARAM(&mut search as *mut Search as isize));
                    (!search.found.is_invalid()).then_some(search.found)
                };
                let status = GetDlgItem(Some(frame), 14).unwrap();
                wait_for(|| {
                    let Some(popup) = find_popup() else {
                        return false;
                    };
                    let Ok(apply) = GetDlgItem(Some(popup), 10) else {
                        return false;
                    };
                    let Ok(cancel) = GetDlgItem(Some(popup), 11) else {
                        return false;
                    };
                    IsWindowVisible(apply).as_bool()
                        && IsWindowEnabled(apply).as_bool()
                        && IsWindowVisible(cancel).as_bool()
                        && IsWindowEnabled(cancel).as_bool()
                        && text(status).starts_with("Revert file src/file_000.rs [default]")
                });
                let popup = find_popup().expect("floating action popup");
                let apply = GetDlgItem(Some(popup), 10).unwrap();
                let cancel = GetDlgItem(Some(popup), 11).unwrap();
                assert!(IsWindowVisible(apply).as_bool() && IsWindowEnabled(apply).as_bool());
                assert!(IsWindowVisible(cancel).as_bool() && IsWindowEnabled(cancel).as_bool());
                let mut frame_rect = RECT::default();
                let mut popup_rect = RECT::default();
                GetWindowRect(frame, &mut frame_rect).unwrap();
                GetWindowRect(popup, &mut popup_rect).unwrap();
                assert!(
                    popup_rect.right > popup_rect.left && popup_rect.bottom > popup_rect.top,
                    "floating action popup must have non-zero geometry"
                );
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(10)), None);
                let SourceLiveCommand::FileAction { owner: actual_owner, context: actual_context, action, reply } =
                    received.recv_timeout(Duration::from_secs(10)).unwrap() else {
                        panic!("confirmed action must reach the existing source actor");
                    };
                assert_eq!(actual_owner, owner);
                assert_eq!(actual_context.as_deref(), Some(&context));
                assert_eq!(action, NativeFileAction::Revert);
                // The actor is a fixture. No repository mutation is performed.
                reply.send(NativeActionReply { owner, result: NativeActionResult::Applied("Fixture action result.".into()), inspection: false }).unwrap();
                soda_windows::wake_ui_thread(ui_thread).unwrap();
                wait_for(|| text(status).lines().next() == Some("src/file_000.rs [default]: Fixture action result."));
                println!("action-proof: current owner, measured prompt, enabled Apply/Cancel, Revert request, fixture result");
            });
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            result
        }));
        Ok(())
    }, |_| Ok(()), runtime).unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

#[test]
fn menu_bar_measurement_uses_visible_menu_font_text_without_popup_gutter() {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut measured = 0;
    let mut expected = 0;
    soda_windows::run(
        vec![fixture(0)],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let mut info = MENUITEMINFOW {
                cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_DATA,
                ..Default::default()
            };
            GetMenuItemInfoW(GetMenu(frame), 0, true, &mut info).unwrap();
            let mut item = MEASUREITEMSTRUCT {
                CtlType: ODT_MENU,
                itemData: info.dwItemData,
                ..Default::default()
            };
            SendMessageW(
                frame,
                WM_MEASUREITEM,
                None,
                Some(LPARAM(&mut item as *mut _ as isize)),
            );
            measured = item.itemWidth;
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                GetDpiForWindow(frame),
            )
            .unwrap();
            let dc = GetDC(Some(frame));
            let font = CreateFontIndirectW(&metrics.lfMenuFont);
            let old = SelectObject(dc, font.into());
            let mut label: Vec<u16> = "&File".encode_utf16().collect();
            let mut rect = RECT::default();
            DrawTextW(dc, &mut label, &mut rect, DT_CALCRECT | DT_SINGLELINE);
            expected = (rect.right - rect.left) as u32 + (12 * GetDpiForWindow(frame) + 48) / 96;
            SelectObject(dc, old);
            DeleteObject(font.into()).ok().unwrap();
            ReleaseDC(Some(frame), dc);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    // File reserves the approved leading inset, not popup check/shortcut columns.
    assert_eq!(
        measured, expected,
        "bar width must include the measured label and reference inset, not a popup gutter"
    );
}

#[test]
fn theme_button_paints_the_bundled_sun_image_at_native_dpi() {
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let mut mismatch = 0;
    soda_windows::run(
        vec![fixture(0)],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let toolbar = child(frame, "ToolbarWindow32");
            let dpi = GetDpiForWindow(frame);
            let size = ((15 * dpi + 48) / 96) as i32;
            let mut rect = RECT::default();
            SendMessageW(
                toolbar,
                TB_GETRECT,
                Some(WPARAM(73)),
                Some(LPARAM(&mut rect as *mut _ as isize)),
            );
            let dc = GetDC(Some(toolbar));
            let actual = CreateCompatibleDC(Some(dc));
            let expected = CreateCompatibleDC(Some(dc));
            let actual_bitmap = CreateCompatibleBitmap(dc, rect.right, rect.bottom);
            let expected_bitmap = CreateCompatibleBitmap(dc, size, size);
            let old_actual = SelectObject(actual, actual_bitmap.into());
            let old_expected = SelectObject(expected, expected_bitmap.into());
            SendMessageW(
                toolbar,
                WM_PRINTCLIENT,
                Some(WPARAM(actual.0 as usize)),
                Some(LPARAM(PRF_CLIENT as isize)),
            );
            // The approved slate surface is behind the icon and visible theme label.
            SetDCBrushColor(expected, windows::Win32::Foundation::COLORREF(0x00221e1b));
            FillRect(
                expected,
                &RECT {
                    right: size,
                    bottom: size,
                    ..RECT::default()
                },
                HBRUSH(GetStockObject(DC_BRUSH).0),
            );
            // The checked-in artwork is the independent image oracle, not a redraw of its shape.
            let ico = include_bytes!("../../assets/sun-dark.ico");
            let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
            let entry = (0..count)
                .map(|index| 6 + index * 16)
                .find(|offset| i32::from(ico[*offset]) == size)
                .unwrap();
            let length =
                u32::from_le_bytes(ico[entry + 8..entry + 12].try_into().unwrap()) as usize;
            let offset =
                u32::from_le_bytes(ico[entry + 12..entry + 16].try_into().unwrap()) as usize;
            let icon = CreateIconFromResourceEx(
                &ico[offset..offset + length],
                true,
                0x00030000,
                size,
                size,
                LR_DEFAULTCOLOR,
            )
            .unwrap();
            DrawIconEx(expected, 0, 0, icon, size, size, 0, None, DI_NORMAL).unwrap();
            let mut refresh_rect = RECT::default();
            assert_ne!(
                SendMessageW(
                    toolbar,
                    TB_GETRECT,
                    Some(WPARAM(66)),
                    Some(LPARAM(&mut refresh_rect as *mut _ as isize)),
                )
                .0,
                0
            );
            assert_eq!(
                rect.right - rect.left,
                refresh_rect.right - refresh_rect.left,
                "theme button must use icon-only width"
            );
            // The icon-only theme button centers its sun icon inside the button bounds.
            let left = (rect.left + rect.right - size) / 2;
            let top = (rect.top + rect.bottom - size) / 2;
            for y in 0..size {
                for x in 0..size {
                    if GetPixel(actual, left + x, top + y) != GetPixel(expected, x, y) {
                        mismatch += 1;
                    }
                }
            }
            DestroyIcon(icon).unwrap();
            SelectObject(actual, old_actual);
            SelectObject(expected, old_expected);
            DeleteObject(actual_bitmap.into()).ok().unwrap();
            DeleteObject(expected_bitmap.into()).ok().unwrap();
            DeleteDC(actual).ok().unwrap();
            DeleteDC(expected).ok().unwrap();
            ReleaseDC(Some(toolbar), dc);
            println!("bundled-image-oracle: dpi={dpi} size={size} mismatchedPixels={mismatch}");
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        mismatch, 0,
        "the theme button must paint the actual designed sun image"
    );
}

#[test]
fn steady_status_is_a_measured_text_line_not_a_toolbar_height_form() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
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
    let mut measured = 0;
    let mut expected = 0;
    soda_windows::run_live_sources(
        vec![file],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let status = GetDlgItem(Some(frame), 14).unwrap();
            let mut rect = RECT::default();
            GetWindowRect(status, &mut rect).unwrap();
            measured = rect.bottom - rect.top;
            let dc = GetDC(Some(status));
            let font = HFONT(SendMessageW(status, WM_GETFONT, None, None).0 as *mut _);
            let previous = SelectObject(dc, font.into());
            let mut metrics = TEXTMETRICW::default();
            GetTextMetricsW(dc, &mut metrics).ok().unwrap();
            let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(status);
            expected = (((25 * dpi + 48) / 96) as i32).max(
                metrics.tmHeight
                    + 2 * windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(SM_CYEDGE, dpi),
            );
            SelectObject(dc, previous);
            ReleaseDC(Some(status), dc);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    assert_eq!(
        measured, expected,
        "the reference status band must fit its actual native font"
    );
}

#[test]
fn source_status_tracks_loading_real_error_read_only_and_ready_adoptions() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
    let (commands, _received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity.clone()],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(
        vec![file.clone()],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let frame = frame.0 as usize;
            let ui_thread = soda_windows::current_ui_thread();
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(frame as *mut _);
                let result = std::panic::catch_unwind(|| {
                    for (step, loading, error, source, expected) in [
                        (2, true, None, SourceIdentity::WorkingSet, "Loading..."),
                        (
                            3,
                            false,
                            Some("fixture read failure"),
                            SourceIdentity::WorkingSet,
                            "Source error: fixture read failure",
                        ),
                        (
                            4,
                            false,
                            None,
                            SourceIdentity::History {
                                oid: "a".repeat(40),
                            },
                            "Read-only",
                        ),
                        (5, false, None, SourceIdentity::WorkingSet, "Ready"),
                    ] {
                        pending.lock().unwrap().push_back(SourceViewerAdopt {
                            actions_enabled: source == SourceIdentity::WorkingSet,
                            navigation_row: None,
                            merge_files: Vec::new(),
                            merge_transaction: None,
                            inline_notes: Default::default(),
                            adopt: ViewerAdopt {
                                generation: step,
                                loading,
                                error: error.map(str::to_owned),
                                files: vec![file.clone()],
                                selected: 0,
                                destination_line: None,
                                navigation_command_id: None,
                                active_file_identity: Some(identity.clone()),
                                file_identities: vec![identity.clone()],
                            },
                            sources: Vec::new(),
                            source_identity: source,
                            bound_oid: None,
                            pending_oid: None,
                            binding_revision: 1,
                            inventory_revision: 1,
                        });
                        soda_windows::wake_ui_thread(ui_thread).unwrap();
                        wait_for(|| {
                            text(GetDlgItem(Some(frame), 14).unwrap()).lines().next()
                                == Some(expected)
                        });
                        println!("source-status: generation={step} text={expected}");
                    }
                });
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                result
            }));
            Ok(())
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

#[test]
fn filtered_inventory_updates_counts_while_reusing_visible_items() {
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
    let (commands, _received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity, (fixture(1).path, "default".into())],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let (observed, observations) = mpsc::channel::<String>();
    let mut observer = None;
    soda_windows::run_live_sources(
        vec![file, fixture(1)],
        1,
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
            let query: Vec<_> = "file_000".encode_utf16().chain([0]).collect();
            SetWindowTextW(
                GetDlgItem(Some(frame), 60).unwrap(),
                windows::core::PCWSTR(query.as_ptr()),
            )
            .unwrap();
            let frame = frame.0 as usize;
            let ui_thread = soda_windows::current_ui_thread();
            observer = Some(std::thread::spawn(move || {
                let frame = HWND(frame as *mut _);
                let result = std::panic::catch_unwind(|| {
                    let tree = child(frame, "SysTreeView32");
                    let caret = SendMessageW(
                        tree,
                        TVM_GETNEXTITEM,
                        Some(WPARAM(TVGN_CARET as usize)),
                        None,
                    )
                    .0;
                    let status = GetDlgItem(Some(frame), 14).unwrap();
                    let status_count = || {
                        text(status)
                            .lines()
                            .last()
                            .unwrap_or("")
                            .split(" | ")
                            .next()
                            .unwrap_or("")
                            .to_owned()
                    };
                    assert_eq!(status_count(), "1 / 2 files");
                    for (generation, files, expected) in [
                        (2, vec![fixture(0), fixture(1), fixture(2)], "1 / 3 files"),
                        (3, vec![fixture(0)], "1 file"),
                    ] {
                        let identities: Vec<_> = files
                            .iter()
                            .map(|file| (file.path.clone(), "default".into()))
                            .collect();
                        pending.lock().unwrap().push_back(SourceViewerAdopt {
                            actions_enabled: true,
                            navigation_row: None,
                            merge_files: Vec::new(),
                            merge_transaction: None,
                            inline_notes: Default::default(),
                            adopt: ViewerAdopt {
                                generation,
                                loading: false,
                                error: None,
                                files,
                                selected: 0,
                                destination_line: None,
                                navigation_command_id: None,
                                active_file_identity: Some(identities[0].clone()),
                                file_identities: identities,
                            },
                            sources: Vec::new(),
                            source_identity: SourceIdentity::WorkingSet,
                            bound_oid: None,
                            pending_oid: None,
                            binding_revision: 1,
                            inventory_revision: generation,
                        });
                        soda_windows::wake_ui_thread(ui_thread).unwrap();
                        loop {
                            let line = observations.recv_timeout(Duration::from_secs(10)).unwrap();
                            if line.contains("stage=replace-presentation")
                                && line.contains(&format!("generation={generation}"))
                            {
                                break;
                            }
                        }
                        assert_eq!(
                            status_count(),
                            expected,
                            "filtered-out inventory changes still update the total"
                        );
                        assert_eq!(
                            SendMessageW(
                                tree,
                                TVM_GETNEXTITEM,
                                Some(WPARAM(TVGN_CARET as usize)),
                                None
                            )
                            .0,
                            caret
                        );
                    }
                });
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
                result
            }));
            Ok(())
        },
        move |line| {
            observed.send(line.to_owned()).unwrap();
            Ok(())
        },
        runtime,
    )
    .unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

#[test]
fn retained_body_loading_notice_keeps_one_native_status_row_and_accessible_text() {
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    let file = fixture(0);
    let identity = (file.path.clone(), "default".into());
    let (commands, _received) = mpsc::channel();
    let pending = Arc::new(Mutex::new(VecDeque::new()));
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: pending.clone(),
        active_file_identity: Some(identity.clone()),
        file_identities: vec![identity.clone()],
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    let mut observer = None;
    soda_windows::run_live_sources(vec![file.clone()], 1, || unsafe {
        let mut frame = HWND::default();
        EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize)).unwrap();
        MoveWindow(frame, 0, 0, 720, 800, true).unwrap();
        let frame = frame.0 as usize;
        let ui_thread = soda_windows::current_ui_thread();
        observer = Some(std::thread::spawn(move || {
            let frame = HWND(frame as *mut _);
            let result = std::panic::catch_unwind(|| {
                let notice = "Loading source: preserve the selected source body, the exact sidebar viewport, and all action results while the current source worker reads the current file & checks its revision. This diagnostic must remain fully available through status details at the approved narrow frame width.";
                pending.lock().unwrap().push_back(SourceViewerAdopt {
                    actions_enabled: false, navigation_row: None, merge_files: Vec::new(), merge_transaction: None, inline_notes: Default::default(),
                    adopt: ViewerAdopt {
                        generation: 2, loading: true, error: None,
                        files: vec![TextFile { notice: Some(notice.into()), ..file }], selected: 0,
                        destination_line: None, navigation_command_id: None,
                        active_file_identity: Some(identity.clone()), file_identities: vec![identity],
                    },
                    sources: Vec::new(), source_identity: SourceIdentity::WorkingSet,
                    bound_oid: None, pending_oid: None, binding_revision: 1, inventory_revision: 1,
                });
                soda_windows::wake_ui_thread(ui_thread).unwrap();
                let status = GetDlgItem(Some(frame), 14).unwrap();
                wait_for(|| text(status).lines().next() == Some(notice));
                let mut client = RECT::default();
                GetClientRect(status, &mut client).unwrap();
                let mut measured = RECT { right: client.right, ..Default::default() };
                let dc = GetDC(Some(status));
                let font = HFONT(SendMessageW(status, WM_GETFONT, None, None).0 as *mut _);
                let previous = SelectObject(dc, font.into());
                let mut metrics = TEXTMETRICW::default();
                GetTextMetricsW(dc, &mut metrics).ok().unwrap();
                let mut label: Vec<_> = notice.encode_utf16().collect();
                DrawTextW(dc, &mut label, &mut measured, DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(dc, previous);
                ReleaseDC(Some(status), dc);
                assert!(measured.bottom > metrics.tmHeight, "this real-width diagnostic must wrap");
                assert_eq!(
                    client.bottom, (((25 * windows::Win32::UI::HiDpi::GetDpiForWindow(status) + 48) / 96) as i32)
                        .max(metrics.tmHeight + 2 * windows::Win32::UI::HiDpi::GetSystemMetricsForDpi(
                            SM_CYEDGE, windows::Win32::UI::HiDpi::GetDpiForWindow(status))),
                    "long notices retain the reference single-row status band"
                );
                assert_eq!(text(status).lines().next(), Some(notice), "the native control retains the complete accessible notice");
                assert_eq!(GetWindowLongW(status, GWL_STYLE) & 0x80, 0x80, "literal diagnostic ampersands use SS_NOPREFIX");
            });
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).unwrap();
            result
        }));
        Ok(())
    }, |_| Ok(()), runtime).unwrap();
    observer.unwrap().join().unwrap().unwrap();
}

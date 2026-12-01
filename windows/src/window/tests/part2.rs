use super::*;

#[test]
fn status_closure_one_native_row_keeps_notice_independent_geometry() -> windows::core::Result<()> {
    use windows::Win32::Graphics::Gdi::*;
    let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenCompactRowRed"))?;
    let state = &mut fixture.state;
    let _requests = source_runtime_for_state(state);

    state.dpi_x.set(120);
    state.dpi_y.set(120);
    state.update_control_font(fixture._frame.1.clone())?;
    state.resize(state.frame)?;
    let geometry = status_closure_geometry(state)?;
    let row = unsafe {
        let dc = GetDC(Some(state.action_label));
        let font = HFONT(SendMessageW(state.action_label, WM_GETFONT, None, None).0 as *mut _);
        let previous = SelectObject(dc, font.into());
        let mut metrics = TEXTMETRICW::default();
        let result = GetTextMetricsW(dc, &mut metrics).ok();
        SelectObject(dc, previous);
        ReleaseDC(Some(state.action_label), dc);
        result?;
        metrics.tmHeight
    };
    println!(
        "compact-row-red status={} native_font_row={row} pane={} tree={}",
        geometry.0, geometry.2, geometry.3
    );
    assert_eq!(
        geometry.0,
        (((25 * state.dpi_y.get() + 48) / 96) as i32).max(row),
        "the reference band fits one native font row, not the longest notice"
    );
    Ok(())
}

pub(super) fn status_closure_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
    let mut fixture = source_fixture(name)?;
    let state = &mut fixture.state;
    // These are the same native child classes, never a shown frame.
    unsafe {
        use windows::Win32::UI::Controls::*;
        let count = SendMessageW(state.toolbar, TB_BUTTONCOUNT, None, None).0;
        for index in (0..count).rev() {
            assert_ne!(
                SendMessageW(
                    state.toolbar,
                    TB_DELETEBUTTON,
                    Some(WPARAM(index as usize)),
                    None
                )
                .0,
                0
            );
        }
        shell::populate_toolbar(state.toolbar, false)?;
        let mut client = RECT::default();
        let mut outer = RECT::default();
        GetClientRect(state.frame, &mut client)?;
        GetWindowRect(state.frame, &mut outer)?;
        // The admitted runtime failure was measured at a 1343 x 872 client.
        MoveWindow(
            state.frame,
            0,
            0,
            1343 + outer.right - outer.left - client.right,
            872 + outer.bottom - outer.top - client.bottom,
            false,
        )?;
    }
    state.files.borrow_mut()[0].path = "a.txt".into();
    state.files.borrow_mut()[1].path = "docs/NATIVE-VDIFF.md".into();
    Ok(fixture)
}

pub(super) fn status_closure_descriptor(file: &TextFile, kind: usize) -> TextFile {
    // Actor descriptor provenance: review_display::project_captured_file,
    // shared-core captured record and the current repository documentation.
    // Read fixture files at test runtime so changes outside `windows/` do not
    // invalidate Cargo's fingerprint for `soda-windows`.
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let capture_text = std::fs::read_to_string(
        manifest_dir.join("../tests/fixtures/shared-core/diff-one.capture.json"),
    )
    .unwrap();
    let capture: serde_json::Value = serde_json::from_str(&capture_text).unwrap();
    let mut record = capture["data"][1].clone();
    let object = record.as_object_mut().unwrap();
    for key in ["oldContent", "newContent", "orig", "changed"] {
        object.remove(key);
    }
    object.insert("path".into(), file.path.clone().into());
    let source = std::fs::read_to_string(manifest_dir.join("../docs/NATIVE-VDIFF.md")).unwrap();
    let patch = format!(
        "@@ -0,0 +1,{} @@\n{}",
        source.lines().count(),
        source
            .lines()
            .map(|line| format!("+{line}\n"))
            .collect::<String>()
    );
    object.insert("diff".into(), patch.into());
    let path = record["path"].as_str().unwrap();
    let notice = match kind {
        0 => format!("Captured patch only — {path}\nFull source text is unavailable. No source reconstruction or mutation."),
        1 => format!("Source unavailable — {path}\nCaptured input is read-only. old full text is unavailable."),
        2 => format!("Binary content — {path}\nCaptured input is read-only. Source text is unavailable."),
        _ => format!("Source error: provider refused {path}"),
    };
    TextFile {
        path: path.into(),
        status: None,
        notice: Some(notice),
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(String::new()),
        rows: Vec::new(),
    }
}

pub(super) fn status_closure_geometry(
    state: &State,
) -> windows::core::Result<(i32, i32, i32, i32)> {
    // Native STATIC paint uses this DC/font/wrapping contract.
    unsafe {
        let mut status = RECT::default();
        let mut pane = RECT::default();
        let mut tree = RECT::default();
        GetClientRect(state.action_label, &mut status)?;
        GetClientRect(state.pane, &mut pane)?;
        GetClientRect(state.tree, &mut tree)?;
        let required = shell::status_message_height(state.action_label, status.right, "")?;
        Ok((status.bottom, required, pane.bottom, tree.bottom))
    }
}

#[test]
fn status_closure_compact_status_restores_and_fits_native_geometry() -> windows::core::Result<()> {
    let mut fixture = status_closure_fixture(w!("SodaHiddenStatusGeometryClosure"))?;
    let state = &mut fixture.state;
    let _requests = source_runtime_for_state(state);

    state.resize(state.frame)?;
    let body = state.files.borrow()[0].clone();
    state.files.borrow_mut()[0] = status_closure_descriptor(&body, 0);
    state.publish_command_state()?;
    state.resize(state.frame)?;
    let patch_geometry = status_closure_geometry(state)?;
    state.files.borrow_mut()[0] = body;
    state.publish_command_state()?;
    let short = status_closure_geometry(state)?;
    println!("status-closure-retained patch={patch_geometry:?} ready={short:?}");
    assert!(
        short.0 >= short.1,
        "complete Ready text fits the measured reservation"
    );
    assert_eq!(
        (short.0, short.2, short.3),
        (patch_geometry.0, patch_geometry.2, patch_geometry.3),
        "returning to Ready preserves status, pane and tree geometry"
    );
    assert!(
        short.2 > 0 && short.3 > 0,
        "native diff and tree have usable client areas"
    );
    for (width, dpi) in [(1343, 96), (900, 120), (1343, 144)] {
        state.dpi_x.set(dpi);
        state.dpi_y.set(dpi);
        unsafe {
            MoveWindow(state.frame, 0, 0, width, 872, false)?;
        }
        state.pending_focus.replace(state.document_identity(0));
        let query: Vec<_> = "docs/".encode_utf16().chain([0]).collect();
        unsafe {
            SetWindowTextW(state.chrome.search, PCWSTR(query.as_ptr()))?;
        }
        state.rebuild_file_tree()?;
        state.publish_command_state()?;
        let text = state.action_edit_text(state.action_label)?;
        assert!(
            text.starts_with("Ready\n1 / 2 files | Working changes | a.txt +0 -0 |")
                && text.ends_with("UTF-8")
        );
        let geometry = status_closure_geometry(state)?;
        println!(
            "status-closure-visible width={width} dpi={dpi} geometry={geometry:?} text={text:?}"
        );
        assert_eq!(
            geometry.0,
            (((25 * dpi + 48) / 96) as i32).max(geometry.1),
            "counts, pending and filtered-owner text fit native paint geometry"
        );
        assert!(geometry.2 > 0 && geometry.3 > 0);
        state.pending_focus.replace(None);
    }

    let descriptor = status_closure_descriptor(&state.files.borrow()[0], 0);
    state.files.borrow_mut()[0] = descriptor;
    state.replace_presentation()?;
    state.draw_rows()?;
    state.resize(state.frame)?;
    let snapshot = state.visible.lock().unwrap();
    assert!(snapshot.text.contains("Captured patch only — a.txt"));
    assert!(snapshot.text.contains("Full source text is unavailable."));
    drop(snapshot);
    let geometry = status_closure_geometry(state)?;
    assert_eq!(
        geometry.0,
        (((25 * state.dpi_y.get() + 48) / 96) as i32).max(geometry.1)
    );
    assert!(
        geometry.2 > 0 && geometry.3 > 0,
        "Single keeps raw fallback in its body, not status"
    );
    Ok(())
}

#[test]
fn status_closure_native_static_paints_selected_file_status() -> windows::core::Result<()> {
    use windows::Win32::Graphics::Gdi::*;
    let mut fixture = status_closure_fixture(w!("SodaHiddenStatusNativePaintClosure"))?;
    let state = &mut fixture.state;
    let _requests = source_runtime_for_state(state);

    state.resize(state.frame)?;
    state.pending_focus.replace(state.document_identity(0));
    let query: Vec<_> = "docs/".encode_utf16().chain([0]).collect();
    unsafe {
        SetWindowTextW(state.chrome.search, PCWSTR(query.as_ptr()))?;
    }
    state.rebuild_file_tree()?;
    state.publish_command_state()?;
    let text = state.action_edit_text(state.action_label)?;
    let ink = unsafe {
        let mut client = RECT::default();
        GetClientRect(state.action_label, &mut client)?;
        let dc = GetDC(Some(state.action_label));
        let font = HFONT(SendMessageW(state.action_label, WM_GETFONT, None, None).0 as *mut _);
        let previous = SelectObject(dc, font.into());
        let mut metrics = TEXTMETRICW::default();
        GetTextMetricsW(dc, &mut metrics).ok()?;
        let mut wide: Vec<_> = text.encode_utf16().collect();
        let mut paint = RECT {
            right: client.right,
            ..Default::default()
        };
        DrawTextW(
            dc,
            &mut wide,
            &mut paint,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        SelectObject(dc, previous);
        println!(
            "status-closure-native-paint client={} required={} font={} text={text:?}",
            client.bottom, paint.bottom, metrics.tmHeight
        );
        assert_eq!(
            client.bottom,
            (((25 * state.dpi_y.get() + 48) / 96) as i32).max(paint.bottom),
            "independent native paint measurement fits the real STATIC client"
        );
        let memory = CreateCompatibleDC(Some(dc));
        let bitmap = CreateCompatibleBitmap(dc, client.right, client.bottom);
        let previous = SelectObject(memory, bitmap.into());
        SendMessageW(
            state.action_label,
            WM_PRINTCLIENT,
            Some(WPARAM(memory.0 as usize)),
            Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
        );
        SelectObject(memory, previous);
        let mut pixels = vec![0u32; (client.right * client.bottom) as usize];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: client.right,
                biHeight: -client.bottom,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = GetDIBits(
            dc,
            bitmap,
            0,
            client.bottom as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap.into()).ok()?;
        DeleteDC(memory).ok()?;
        ReleaseDC(Some(state.action_label), dc);
        assert_eq!(rows, client.bottom);
        let background = pixels[0] & 0x00ff_ffff;
        pixels
            .chunks((client.right * metrics.tmHeight) as usize)
            .map(|band| {
                band.iter()
                    .filter(|pixel| (**pixel & 0x00ff_ffff) != background)
                    .count()
            })
            .collect::<Vec<_>>()
    };
    println!("status-closure-native-paint glyph_pixels_per_text_row={ink:?}");
    assert!(
        ink.iter().all(|count| *count > 0),
        "every measured text row has actual STATIC glyph paint"
    );
    assert!(
        text.starts_with("Ready\n1 / 2 files | Working changes | a.txt +0 -0 |")
            && text.ends_with("UTF-8")
    );
    Ok(())
}

pub(super) fn source_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
    let mut fixture = cached_scroll_hidden_fixture(name)?;
    let state = &mut fixture.state;
    // SAFETY: These controls and callbacks belong only to the invisible fixture.
    unsafe {
        use windows::Win32::UI::Controls::*;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_TREEVIEW_CLASSES,
        })
        .ok()?;
        SetWindowLongPtrW(
            state.frame,
            GWLP_USERDATA,
            &**state as *const State as isize,
        );
        SetWindowLongPtrW(state.frame, GWLP_WNDPROC, procedure as *const () as isize);
        state.tree = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            WC_TREEVIEWW,
            None,
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WS_HSCROLL,
            0,
            0,
            200,
            100,
            Some(state.frame),
            None,
            None,
            None,
        )?;
        state.action_label = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            None,
            WS_CHILD | STATUS_STYLE,
            0,
            0,
            1,
            1,
            Some(state.frame),
            Some(HMENU(ACTION_STATUS_CONTROL as *mut c_void)),
            None,
            None,
        )?;
        for control in [
            &mut state.chrome.search_field,
            &mut state.chrome.clear_search,
            &mut state.chrome.source,
            &mut state.chrome.source_caption,
        ] {
            *control = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WS_CHILD,
                0,
                0,
                1,
                1,
                Some(state.frame),
                None,
                None,
                None,
            )?;
        }
        SetWindowTextW(state.chrome.source, w!("Working changes"))?;
        state.chrome.search = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("EDIT"),
            None,
            WS_CHILD,
            0,
            0,
            1,
            1,
            Some(state.frame),
            None,
            None,
            None,
        )?;
    }
    state.anchor.set(None);
    state.selected.set(0);
    state.scroll_y.set(0);
    state.files.borrow_mut()[1].path = "other.txt".into();
    Ok(fixture)
}

#[test]
fn refresh_spinner_starts_advances_and_stops() -> windows::core::Result<()> {
    let fixture = status_closure_fixture(w!("SodaRefreshSpinner"))?;
    let state = &fixture.state;
    state.start_refresh_spinner()?;
    assert!(state.refresh_loading.get());
    assert_eq!(state.refresh_spinner_phase.get(), 0);
    state.advance_refresh_spinner()?;
    assert_eq!(state.refresh_spinner_phase.get(), 1);
    state.stop_refresh_spinner()?;
    assert!(!state.refresh_loading.get());
    Ok(())
}

#[test]
fn refresh_pulse_colors_oscillate_inside_button() {
    for theme in [shell::Theme::Dark, shell::Theme::Light] {
        let palette = theme.palette();
        let (bg0, border0, icon0) = shell::refresh_pulse_colors(theme, 0);
        let (bg4, border4, icon4) = shell::refresh_pulse_colors(theme, 4);
        let (bg7, border7, icon7) = shell::refresh_pulse_colors(theme, 7);
        assert_ne!(bg0, palette.surface, "phase 0 must already show a pulse");
        assert_ne!(bg0, bg4, "pulse peak must differ from phase 0");
        assert_ne!(border0, border4, "border must pulse with fill");
        assert_eq!(icon0, palette.muted);
        assert_eq!(icon4, palette.foreground);
        assert_eq!(
            (bg7, border7, icon7),
            shell::refresh_pulse_colors(theme, 1),
            "pulse wave must be symmetric across the 8-phase cycle"
        );
    }
}

pub(super) fn source_runtime_for_state(state: &mut State) -> Receiver<SourceLiveCommand> {
    let (commands, receive) = mpsc::channel();
    let identities: Vec<_> = state
        .files
        .borrow()
        .iter()
        .map(|file| (file.path.clone(), "default".to_owned()))
        .collect();
    let active = identities[0].clone();
    state.live_generation.set(1);
    state
        .live_source_identity
        .replace(SourceIdentity::WorkingSet);
    state.live_binding_revision.set(1);
    state.live_inventory_revision.set(1);
    state.live_identities.replace(identities.clone());
    state.live_active.replace(Some(active.clone()));
    state.live_confirmed.replace(Some(active.clone()));
    state.live = Some(SourceRuntime {
        generation: 1,
        commands,
        pending: Arc::new(Mutex::new(VecDeque::new())),
        active_file_identity: Some(active),
        file_identities: identities,
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    });
    receive
}

#[derive(Default)]
#[repr(C)]
struct ProcessMemory {
    size: u32,
    faults: u32,
    peak_working: usize,
    working: usize,
    peak_paged: usize,
    paged: usize,
    peak_nonpaged: usize,
    nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
}

fn process_memory() -> windows::core::Result<ProcessMemory> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32GetProcessMemoryInfo(
            process: windows::Win32::Foundation::HANDLE,
            counters: *mut ProcessMemory,
            size: u32,
        ) -> windows::core::BOOL;
    }
    let mut memory = ProcessMemory {
        size: std::mem::size_of::<ProcessMemory>() as u32,
        ..Default::default()
    };
    // SAFETY: PROCESS_MEMORY_COUNTERS_EX has its documented ABI and exact cb size.
    unsafe {
        K32GetProcessMemoryInfo(
            windows::Win32::System::Threading::GetCurrentProcess(),
            &mut memory,
            std::mem::size_of::<ProcessMemory>() as u32,
        )
        .ok()?;
    }
    Ok(memory)
}

#[test]
fn retained_native_layouts_share_one_current_cache() -> windows::core::Result<()> {
    let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenRetainedNativeOwners"))?;
    let state = &fixture.state;
    cached_scroll_source_workload(state);
    let before_work = state.render_work.get();
    let before = process_memory()?;
    state.draw_rows()?;
    let full = process_memory()?;
    let mut paint = Rc::try_unwrap(state.measured_paint.replace(None).unwrap())
        .map_err(|_| invalid_text("retained native measurement cache has an unexpected owner"))?;
    assert!(Rc::ptr_eq(&state.layouts.borrow(), &paint.layouts));
    let source_layouts = paint.layouts.len();
    let text_pointer = state.visible.lock().unwrap().text.as_ptr();
    state.layouts.replace(Rc::default());
    paint.layouts = Rc::default();
    let after_sources = process_memory()?;
    let mut gutters = 0;
    for row in &mut paint.rows {
        if let RowPaintKind::Source {
            gutters: layouts, ..
        } = &mut row.kind
        {
            gutters += layouts.len();
            layouts.clear();
        }
    }
    let after_gutters = process_memory()?;
    let created = state.render_work.get().layouts - before_work.layouts;
    assert!(source_layouts > 0 && gutters > 0 && source_layouts + gutters <= created);
    assert_eq!(state.visible.lock().unwrap().text.as_ptr(), text_pointer);
    println!("native-cache-retained source_layouts={source_layouts} gutter_layouts={gutters} created_layouts={created} private_before={} private_full={} private_after_source_layout_release={} private_after_gutter_release={} document_bytes={}",
        before.private, full.private, after_sources.private, after_gutters.private,
        state.visible.lock().unwrap().text.len());
    Ok(())
}

#[test]
fn refresh_shortcut_dispatches_without_rebuilding_confirmed_source() -> windows::core::Result<()> {
    let mut fixture = status_closure_fixture(w!("SodaHiddenRefreshDispatch"))?;
    let state = &mut fixture.state;
    let requests = source_runtime_for_state(state);

    state.resize(state.frame)?;
    state.draw_rows()?;
    let text = state.visible.lock().unwrap().text.clone();
    let work = state.render_work.get();
    let key = MSG {
        hwnd: state.pane,
        message: WM_KEYDOWN,
        wParam: WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_F5.0 as usize),
        ..Default::default()
    };
    let dispatched = unsafe { shell::shortcut(&key, state.frame) };
    let command = matches!(requests.try_recv(), Ok(SourceLiveCommand::Refresh));
    let pending_status = state.action_edit_text(state.action_label)?;
    println!("refresh-dispatch pending_status={pending_status:?}");
    assert!(
        dispatched
            && command
            && pending_status.starts_with("Ready\n2 files | Working changes | a.txt +0 -0 |")
            && state.visible.lock().unwrap().text == text
            && state.render_work.get().layouts == work.layouts
            && state.render_work.get().documents == work.documents,
        "F5 must dispatch refresh without rebuilding the confirmed selected-file document"
    );
    Ok(())
}

#[test]
fn ctrl_shift_r_maps_to_reset_window_position_shortcut() {
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x52, true, false, true),
        Some(shell::RESET_POSITION)
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x52, true, true, true),
        None
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x52, true, false, false),
        None
    );
}

#[test]
fn ctrl_f_and_f3_map_to_in_file_find_shortcuts() {
    let f3 = windows::Win32::UI::Input::KeyboardAndMouse::VK_F3.0 as usize;
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x46, true, false, false),
        Some(shell::FIND_IN_FILE)
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x46, true, false, true),
        None
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, 0x46, true, true, false),
        None
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, f3, false, false, false),
        Some(shell::FIND_NEXT)
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, f3, false, false, true),
        Some(shell::FIND_PREVIOUS)
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, f3, true, false, false),
        None
    );
    assert_eq!(
        shell::shortcut_command(WM_KEYDOWN, f3, false, true, false),
        None
    );
}

pub(super) fn attach_find_bar_controls(fixture: &mut RecoveryFixture) -> windows::core::Result<()> {
    let frame = fixture.state.frame;
    // SAFETY: Temporarily detach GWLP_USERDATA while mutating `fixture.state` so no
    // Win32 callback can alias `&mut State`, then restore the pointer before subclassing.
    unsafe {
        let saved_userdata = GetWindowLongPtrW(frame, GWLP_USERDATA);
        SetWindowLongPtrW(frame, GWLP_USERDATA, 0);
        let instance = GetModuleHandleW(None)?.into();
        let hidden_child = |class, title, id: usize, style| {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                title,
                WS_CHILD | style,
                0,
                0,
                0,
                0,
                Some(frame),
                Some(HMENU(id as *mut c_void)),
                Some(instance),
                None,
            )
        };
        let result = (|| -> windows::core::Result<()> {
            let state = &mut fixture.state;
            state.chrome.find_field = hidden_child(
                w!("STATIC"),
                w!(""),
                shell::FIND_FIELD,
                WINDOW_STYLE(0x010d) | WS_CLIPSIBLINGS,
            )?;
            state.chrome.find_input = hidden_child(
                w!("EDIT"),
                w!(""),
                shell::FIND_INPUT,
                WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            )?;
            state.chrome.find_status = hidden_child(
                w!("STATIC"),
                w!(""),
                shell::FIND_STATUS,
                WINDOW_STYLE(0x0202),
            )?;
            state.chrome.find_case = hidden_child(
                w!("BUTTON"),
                w!("Match case"),
                shell::FIND_CASE,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            state.chrome.find_prev = hidden_child(
                w!("BUTTON"),
                w!("Previous match"),
                shell::FIND_PREVIOUS,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            state.chrome.find_next = hidden_child(
                w!("BUTTON"),
                w!("Next match"),
                shell::FIND_NEXT,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            state.chrome.find_close = hidden_child(
                w!("BUTTON"),
                w!("Close find bar"),
                shell::FIND_CLOSE,
                WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            )?;
            Ok(())
        })();
        SetWindowLongPtrW(frame, GWLP_USERDATA, saved_userdata);
        result?;
    }
    fixture.state.install_find_input_subclass();
    Ok(())
}

#[test]
fn find_in_file_opens_searches_navigates_expands_folds_and_closes() -> windows::core::Result<()> {
    let mut fixture = status_closure_fixture(w!("SodaHiddenFindInFile"))?;
    attach_find_bar_controls(&mut fixture)?;
    let state = &fixture.state;

    let mut old_text = String::new();
    let mut new_text = String::new();
    let mut rows = Vec::new();
    let mut old_off = 0usize;
    let mut new_off = 0usize;
    for i in 0..40usize {
        let line = if i == 10 {
            "hidden NEEDLE inside fold\n".to_owned()
        } else {
            format!("context line {i}\n")
        };
        let o_span = soda_ui_contract::SourceLine {
            number: i + 1,
            start: soda_ui_contract::Utf8Offset(old_off),
            end: soda_ui_contract::Utf8Offset(old_off + line.len()),
        };
        let n_span = soda_ui_contract::SourceLine {
            number: i + 1,
            start: soda_ui_contract::Utf8Offset(new_off),
            end: soda_ui_contract::Utf8Offset(new_off + line.len()),
        };
        old_text.push_str(&line);
        new_text.push_str(&line);
        old_off += line.len();
        new_off += line.len();
        rows.push(soda_ui_contract::DisplayRow {
            kind: RowKind::Context,
            old: Some(o_span),
            new: Some(n_span),
        });
    }
    let del_line = "old needle line\n";
    let ins_line = "new needle line\n";
    let del_span = soda_ui_contract::SourceLine {
        number: 41,
        start: soda_ui_contract::Utf8Offset(old_off),
        end: soda_ui_contract::Utf8Offset(old_off + del_line.len()),
    };
    old_text.push_str(del_line);
    let ins_span = soda_ui_contract::SourceLine {
        number: 41,
        start: soda_ui_contract::Utf8Offset(new_off),
        end: soda_ui_contract::Utf8Offset(new_off + ins_line.len()),
    };
    new_text.push_str(ins_line);
    new_off += ins_line.len();
    rows.push(soda_ui_contract::DisplayRow {
        kind: RowKind::Delete,
        old: Some(del_span),
        new: None,
    });
    rows.push(soda_ui_contract::DisplayRow {
        kind: RowKind::Insert,
        old: None,
        new: Some(ins_span),
    });
    // Add enough trailing inserted lines so the vertical scrollbar is already present
    // before opening the find bar; opening it is then a pure height-only resize.
    for extra in 0..30usize {
        let line = format!("trailing line {extra}\n");
        let span = soda_ui_contract::SourceLine {
            number: 42 + extra,
            start: soda_ui_contract::Utf8Offset(new_off),
            end: soda_ui_contract::Utf8Offset(new_off + line.len()),
        };
        new_off += line.len();
        new_text.push_str(&line);
        rows.push(soda_ui_contract::DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(span),
        });
    }

    *state.files.borrow_mut() = vec![TextFile {
        path: "src/search.rs".to_owned(),
        status: Some(soda_ui_contract::FileStatus::Modified),
        notice: None,
        old: TextSnapshot::new(old_text),
        new: TextSnapshot::new(new_text),
        rows,
    }];
    state.selected.set(0);
    state.all_lines.set(false);
    state.split.set(true);
    state.resize(state.frame)?;
    state.draw_rows()?;
    state.draw_rows()?;

    let mut closed_pane = RECT::default();
    unsafe { GetWindowRect(state.pane, &mut closed_pane)? };
    let projections_before_open = state.render_work.get().source_projections;
    let tokens_before_open = state.render_work.get().tokenizations;

    // Open find bar via WM_COMMAND (Ctrl+F).
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_IN_FILE)),
            None,
        );
    }
    assert!(state.find.borrow().open);
    let mut open_pane = RECT::default();
    unsafe { GetWindowRect(state.pane, &mut open_pane)? };
    assert!(
        open_pane.top > closed_pane.top,
        "docked find bar must shift the diff pane down without overlapping line 1"
    );
    // Height-only resize on open must hit the MeasuredPaint cache (no document re-measurement or re-tokenization).
    state.draw_rows()?;
    assert_eq!(
        state.render_work.get().source_projections,
        projections_before_open
    );
    assert_eq!(state.render_work.get().tokenizations, tokens_before_open);

    // Type query into find_input; EN_CHANGE picks the first match at/after the visible viewport (row 40 -> "2 of 3").
    let needle: Vec<u16> = "needle".encode_utf16().chain([0]).collect();
    unsafe {
        SetWindowTextW(state.chrome.find_input, PCWSTR(needle.as_ptr()))?;
    }
    assert_eq!(state.find.borrow().matches.len(), 3);
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "2 of 3");

    // Next steps to row 41 ("3 of 3"), then wraps to folded row 10 ("1 of 3") and expands its fold.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_NEXT)),
            None,
        );
    }
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "3 of 3");
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_NEXT)),
            None,
        );
    }
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 3");
    // Row 10 was folded; navigating to it must expand its fold so it is presented in visible.rows.
    assert!(
        state
            .visible
            .lock()
            .unwrap()
            .rows
            .iter()
            .any(|row| row.row_index == 10),
        "jumping to a match inside a collapsed context fold must expand that fold"
    );
    // Previous wraps back to "3 of 3".
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_PREVIOUS)),
            None,
        );
    }
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "3 of 3");

    // Toggle Match Case: excludes uppercase "NEEDLE" on row 20, leaving 2 matches.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_CASE)),
            None,
        );
    }
    assert!(state.find.borrow().case_sensitive);
    assert_eq!(state.find.borrow().matches.len(), 2);

    // Close find bar via FIND_CLOSE (Esc) and verify pane restores its original top.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_CLOSE)),
            None,
        );
    }
    assert!(!state.find.borrow().open);
    let mut reopened_closed_pane = RECT::default();
    unsafe { GetWindowRect(state.pane, &mut reopened_closed_pane)? };
    assert_eq!(reopened_closed_pane.top, closed_pane.top);
    Ok(())
}

#[test]
fn find_in_file_seeds_from_single_line_selection_and_updates_on_file_switch(
) -> windows::core::Result<()> {
    let mut fixture = status_closure_fixture(w!("SodaHiddenFindSeed"))?;
    attach_find_bar_controls(&mut fixture)?;
    let state = &fixture.state;

    let first = whitespace_file("", "alpha beta\n");
    let second = whitespace_file("", "gamma beta beta\n");
    *state.files.borrow_mut() = vec![first, second];
    state.selected.set(0);
    state.all_lines.set(true);
    state.split.set(false);
    state.resize(state.frame)?;
    state.draw_rows()?;

    let (start, end, side) = {
        let runs = state.layouts.borrow();
        let run = runs.iter().find(|r| r.selectable).unwrap();
        let body = run.body_bounds();
        // Select "beta" inside "alpha beta".
        (body.start + 6, body.start + 10, run.side)
    };
    state.visible.lock().unwrap().selection = Some(Selection {
        start,
        end,
        side,
        whole_source: false,
    });

    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_IN_FILE)),
            None,
        );
    }
    assert_eq!(state.action_edit_text(state.chrome.find_input)?, "beta");
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 1");

    // Switch to the second file and re-present; find matches must recompute for file 2.
    state.selected.set(1);
    state.replace_presentation()?;
    assert_eq!(state.find.borrow().matches.len(), 2);
    assert_eq!(state.action_edit_text(state.chrome.find_status)?, "1 of 2");
    Ok(())
}

#[test]
fn find_in_file_paints_match_and_active_highlights_to_d2d_dib() -> windows::core::Result<()> {
    let mut fixture = status_closure_fixture(w!("SodaFindPixels"))?;
    attach_find_bar_controls(&mut fixture)?;
    let state = &fixture.state;
    *state.files.borrow_mut() = vec![whitespace_file(
        "first token\nsecond token\n",
        "first token\nsecond token\n",
    )];
    state.selected.set(0);
    state.all_lines.set(true);
    state.split.set(false);
    state.visible.lock().unwrap().selection = None;
    state.resize(state.frame)?;
    state.draw_rows()?;
    let plain = software_pixels(state)?;

    // Open find without resizing frame height differences into the pixel buffer check:
    // compare after setting find open with empty query vs non-empty query.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_IN_FILE)),
            None,
        );
    }
    let empty_open = software_pixels(state)?;
    let query: Vec<u16> = "token".encode_utf16().chain([0]).collect();
    unsafe {
        SetWindowTextW(state.chrome.find_input, PCWSTR(query.as_ptr()))?;
    }
    let first_active = software_pixels(state)?;
    assert_ne!(
        first_active, empty_open,
        "active and inactive find highlights must paint visible highlight pixels"
    );
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_NEXT)),
            None,
        );
    }
    let second_active = software_pixels(state)?;
    assert_ne!(
        second_active, first_active,
        "stepping to the next match must move the active highlight"
    );
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::FIND_CLOSE)),
            None,
        );
    }
    assert_eq!(
        software_pixels(state)?,
        plain,
        "closing find bar must restore original unhighlighted pixels"
    );
    Ok(())
}

#[test]
fn cached_scroll_work_counts_and_full_document_stay_stable() -> windows::core::Result<()> {
    let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheWorkCounts"))?;
    let state = &fixture.state;
    cached_scroll_source_workload(state);
    state.render_work.set(RenderWork::default());
    state.draw_rows()?;
    let cold = state.render_work.get();
    let source_bytes = {
        let files = state.files.borrow();
        let file = &files[state.selected.get()];
        file.old.text().len() + file.new.text().len()
    };
    assert!(cold.layouts >= state.layouts.borrow().len());
    assert_eq!(cold.tokenizations, 2);
    assert_eq!(cold.token_bytes, source_bytes);
    assert_eq!(cold.source_projections, 1);
    assert_eq!(cold.documents, 1);
    let snapshot = state.visible.lock().unwrap();
    let text = snapshot.text.as_ptr();
    let rows = snapshot.rows.as_ptr();
    let bodies = snapshot.bodies.as_ptr();
    let lines = snapshot.lines.as_ptr();
    drop(snapshot);
    for position in [state.max_scroll(), 0] {
        let before = state.render_work.get();
        state.set_scroll(position)?;
        state.draw_rows()?;
        let after = state.render_work.get();
        assert_eq!(
            RenderWork {
                painted_rows: before.painted_rows,
                ..after
            },
            before
        );
        let snapshot = state.visible.lock().unwrap();
        assert_eq!(snapshot.text.as_ptr(), text);
        assert_eq!(snapshot.rows.as_ptr(), rows);
        assert_eq!(snapshot.bodies.as_ptr(), bodies);
        assert_eq!(snapshot.lines.as_ptr(), lines);
        drop(snapshot);
        assert_eq!(state.painted_file_title(), "src/main.rs");
        println!("cached-scroll-counters cold={cold:?} before={before:?} after={after:?}");
    }
    Ok(())
}

#[test]
fn cached_scroll_remeasures_content_geometry_theme_and_recovery_epochs() -> windows::core::Result<()>
{
    let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCacheInvalidations"))?;
    let state = &fixture.state;
    state.files.borrow_mut()[0].path = "first.rs".into();
    state.files.borrow_mut()[1].path = "second.rs".into();
    state.files.borrow_mut()[0].rows[39].kind = RowKind::Insert;
    state.files.borrow_mut()[1].rows[39].kind = RowKind::Insert;

    state.draw_rows()?;
    assert_eq!(
        state.selected.get(),
        0,
        "initial measurement keeps the first file selected"
    );
    for epoch in 0..8 {
        let old = state.layouts.borrow()[0].layout.clone();
        let before = state.render_work.get();
        match epoch {
            0 => state.split.set(false),
            1 => state.all_lines.set(false),
            2 => state.theme.set(shell::Theme::Light),
            3 => {
                state.dpi_x.set(120);
                state.dpi_y.set(120);
            }
            4 => {
                // SAFETY: Resize only this test's invisible pane.
                unsafe { MoveWindow(state.pane, 0, 0, 360, 200, false)? };
            }
            5 => {
                let mut files = state.files.borrow_mut();
                let file = &mut files[0];
                file.new = TextSnapshot::new(file.new.text().replacen("line", "text", 1));
                drop(files);
                state.replace_presentation()?;
            }
            6 => {
                state.live_generation.set(state.live_generation.get() + 1);
                state.replace_presentation()?;
            }
            7 => {
                state.live_source_identity.replace(SourceIdentity::History {
                    oid: "cache-owner-epoch".into(),
                });
                state
                    .live_binding_revision
                    .set(state.live_binding_revision.get() + 1);
                state
                    .live_inventory_revision
                    .set(state.live_inventory_revision.get() + 1);
                state.live_generation.set(state.live_generation.get() + 1);
            }
            _ => unreachable!(),
        }
        state.draw_rows()?;
        assert_ne!(state.layouts.borrow()[0].layout.as_raw(), old.as_raw());
        assert_eq!(state.render_work.get().documents, before.documents + 1);
        assert_eq!(
            state.selected.get(),
            0,
            "selection changed at cache epoch {epoch}"
        );
        assert_eq!(state.painted_file_title(), "first.rs");
        let rebuilt = state.layouts.borrow()[0].layout.clone();
        let work = state.render_work.get();
        state.draw_rows()?;
        assert_eq!(state.layouts.borrow()[0].layout.as_raw(), rebuilt.as_raw());
        assert_eq!(
            RenderWork {
                painted_rows: work.painted_rows,
                ..state.render_work.get()
            },
            work
        );
    }
    let folded_rows = state.visible.lock().unwrap().rows.len();
    assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
    state.expand_fold(0)?;
    state.draw_rows()?;
    assert!(state.visible.lock().unwrap().rows.len() > folded_rows);
    assert!(state.visible.lock().unwrap().text.contains("line"));
    state
        .end_draw_fault
        .set(Some(windows::Win32::Foundation::D2DERR_RECREATE_TARGET));
    assert!(state.draw_rows()?);
    state.draw_rows()?;
    let recovered = state.layouts.borrow()[0].layout.clone();
    state.draw_rows()?;
    assert_eq!(
        state.layouts.borrow()[0].layout.as_raw(),
        recovered.as_raw()
    );
    assert!(fixture
        .diagnostics
        .borrow()
        .iter()
        .any(|line| line.contains("recreated frame presented successfully")));
    Ok(())
}

pub(super) fn cached_scroll_source_workload(state: &State) {
    use soda_ui_contract::{DisplayRow, SourceLine};
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = [
        (
            "src/main.rs",
            std::fs::read_to_string(manifest_dir.join("../src/main.rs")).unwrap(),
        ),
        (
            "Cargo.lock",
            std::fs::read_to_string(manifest_dir.join("../Cargo.lock")).unwrap(),
        ),
    ];
    *state.files.borrow_mut() = sources
        .into_iter()
        .map(|(path, source)| {
            let mut offset = 0;
            let rows = source
                .split_inclusive('\n')
                .enumerate()
                .map(|(index, line)| {
                    let span = SourceLine {
                        number: index + 1,
                        start: Utf8Offset(offset),
                        end: Utf8Offset(offset + line.len()),
                    };
                    offset += line.len();
                    DisplayRow {
                        kind: RowKind::Context,
                        old: Some(span),
                        new: Some(span),
                    }
                })
                .collect();
            TextFile {
                path: path.to_owned(),
                status: None,
                old: TextSnapshot::new(source.to_owned()),
                new: TextSnapshot::new(source.to_owned()),
                notice: None,
                rows,
            }
        })
        .collect();

    state.scroll_y.set(0);
    state.dpi_x.set(120);
    state.dpi_y.set(120);
    state.presentation.set(state.presentation.get() + 1);
}

pub(super) fn cached_scroll_hidden_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
    let mut fixture = recovery_fixture_visibility(name, false)?;
    let state = &mut fixture.state;
    state.selected.set(0);
    // SAFETY: Only an invisible child toolbar of this hidden fixture is created.
    unsafe {
        use windows::Win32::UI::Controls::*;
        InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        })
        .ok()?;
        state.toolbar = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            TOOLBARCLASSNAMEW,
            None,
            WS_CHILD,
            0,
            0,
            1,
            1,
            Some(state.frame),
            None,
            None,
            None,
        )?;
        shell::populate_toolbar(state.toolbar, false)?;
    }
    Ok(fixture)
}

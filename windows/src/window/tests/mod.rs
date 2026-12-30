use super::*;
use soda_native_test_support as renderer_test_resource;

static CLIPBOARD_TEST_LOCK: Mutex<()> = Mutex::new(());

fn clipboard_test_guard() -> std::sync::MutexGuard<'static, ()> {
    CLIPBOARD_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn whitespace_file(old: &str, new: &str) -> TextFile {
    use soda_ui_contract::{DisplayRow, SourceLine};
    let source_rows = |text: &str, old: bool| {
        let mut offset = 0;
        text.split_inclusive('\n')
            .enumerate()
            .map(|(index, text)| {
                let line = SourceLine {
                    number: index + 1,
                    start: Utf8Offset(offset),
                    end: Utf8Offset(offset + text.len()),
                };
                offset += text.len();
                DisplayRow {
                    kind: if old {
                        RowKind::Delete
                    } else {
                        RowKind::Insert
                    },
                    old: old.then_some(line),
                    new: (!old).then_some(line),
                }
            })
            .collect::<Vec<_>>()
    };
    TextFile {
        path: "unicode.rs".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new(old.into()),
        new: TextSnapshot::new(new.into()),
        rows: source_rows(old, true)
            .into_iter()
            .chain(source_rows(new, false))
            .collect(),
    }
}

#[test]
fn hwnd_render_target_properties_force_gdi_compatible_software_rendering(
) -> windows::core::Result<()> {
    let properties = native_hwnd_render_target_properties();
    assert_eq!(properties.r#type, D2D1_RENDER_TARGET_TYPE_SOFTWARE);
    assert_eq!(properties.usage, D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE);
    Ok(())
}

#[test]
fn whitespace_toggle_keeps_real_changes_and_restores_original_rows() -> windows::core::Result<()> {
    let fixture = status_closure_fixture(w!("SodaWhitespaceComparison"))?;
    let state = &fixture.state;
    let old = "let café = 1;\r\n\tkeep();\r\nold();\r\n";
    let new = "let café=1;\n    keep();\nnew();\n";
    let file = whitespace_file(old, new);
    *state.files.borrow_mut() = vec![file.clone()];
    state.selected.set(0);
    state.resize(state.frame)?;
    // SAFETY: Dispatch only to this fixture's owned frame on its UI thread.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::IGNORE_WHITESPACE)),
            None,
        );
    }
    state.draw_rows()?;
    assert_eq!(
        state.files.borrow()[0]
            .rows
            .iter()
            .map(|row| row.kind)
            .collect::<Vec<_>>(),
        [
            RowKind::Context,
            RowKind::Context,
            RowKind::Delete,
            RowKind::Insert
        ],
        "spacing-only lines become context while the real replacement remains"
    );
    assert_eq!(
        state.files.borrow()[0].change_rows().collect::<Vec<_>>(),
        [2]
    );
    assert_eq!(state.files.borrow()[0].old.text(), old);
    assert_eq!(state.files.borrow()[0].new.text(), new);
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::IGNORE_WHITESPACE)),
            None,
        );
    }
    assert_eq!(state.files.borrow()[0], file);
    Ok(())
}

#[test]
fn whitespace_live_adoption_maps_original_navigation_rows() -> windows::core::Result<()> {
    for (class, display, row, line) in [
        (w!("SodaWhitespaceSplitNew"), shell::SPLIT, 5, 3),
        (w!("SodaWhitespaceSplitOld"), shell::SPLIT, 1, 2),
        (w!("SodaWhitespaceUnifiedContext"), shell::UNIFIED, 1, 2),
        (w!("SodaWhitespaceUnifiedDelete"), shell::UNIFIED, 2, 3),
    ] {
        let mut fixture = status_closure_fixture(class)?;
        let state = &mut fixture.state;
        *state.files.borrow_mut() = vec![whitespace_file("start ();\n", "start();\n")];
        let requests = source_runtime_for_state(state);
        state.resize(state.frame)?;
        unsafe {
            for command in [display, shell::IGNORE_WHITESPACE] {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(command)), None);
            }
        }
        let incoming = whitespace_file(
            "alpha();\n\tkeep();\nold();\n",
            "prefix();\nalpha ();\n keep( );\nnew();\n",
        );
        let mut adopt = scroll_reset_rca_adopt(
            state,
            SourceLiveCommand::Select {
                index: 0,
                generation: 2,
                file_identity: state.live_active.borrow().clone(),
                source_identity: state.live_source_identity.borrow().clone(),
                binding_revision: 1,
                inventory_revision: 1,
            },
            std::slice::from_ref(&incoming),
        );
        adopt.navigation_row = Some(row);
        adopt.adopt.destination_line = Some(line);
        adopt.adopt.navigation_command_id = Some("whitespace-navigation".into());
        scroll_reset_rca_queue(state, adopt);
        state.apply_live_adopt()?;
        state.draw_rows()?;
        state.complete_pending_navigation()?;
        assert_eq!(
            state.files.borrow()[0]
                .rows
                .iter()
                .map(|row| row.kind)
                .collect::<Vec<_>>(),
            [
                RowKind::Insert,
                RowKind::Context,
                RowKind::Context,
                RowKind::Delete,
                RowKind::Insert
            ]
        );
        assert!(requests.try_iter().any(|command| matches!(
        command,
        SourceLiveCommand::AcknowledgeNavigation { applied: true, error: None, command_id, .. }
            if command_id == "whitespace-navigation"
    )), "destination row {row} must apply in display mode {display}");
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(shell::IGNORE_WHITESPACE)),
                None,
            );
        }
        assert_eq!(state.files.borrow()[0], incoming);
    }
    Ok(())
}

#[test]
fn idle_source_ticks_preserve_rendered_chrome() {
    thread_local! {
        static PAINTS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    // SAFETY: This replaces only the real viewer frame's procedure on its
    // owning STA. All messages still reach the original procedure.
    unsafe extern "system" fn count_paints(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        PAINTS.with(|paints| {
            let (menu, status) = paints.get();
            paints.set((
                menu + usize::from(message == WM_NCPAINT),
                status + usize::from(message == WM_DRAWITEM && wparam.0 == ACTION_STATUS_CONTROL),
            ));
        });
        unsafe { procedure(hwnd, message, wparam, lparam) }
    }

    // SAFETY: EnumThreadWindows supplies live windows on this test's STA.
    // Only the viewer's registered frame class is returned to the caller.
    unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut name = [0; 64];
            let length = GetClassNameW(hwnd, &mut name);
            if String::from_utf16_lossy(&name[..length as usize]) == "SodaNativeReview" {
                *(data.0 as *mut HWND) = hwnd;
            }
        }
        true.into()
    }

    let _desktop = renderer_test_resource::ActiveDesktop::reserve().unwrap();
    let (commands, _received) = mpsc::channel();
    // The marked column label in the user's screenshot is above this file.
    let source = "### Layout and themes\n";
    let file = TextFile {
        path: "docs/NATIVE-VDIFF.md".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(source.into()),
        rows: vec![soda_ui_contract::DisplayRow {
            kind: RowKind::Insert,
            old: None,
            new: Some(soda_ui_contract::SourceLine {
                number: 1,
                start: Utf8Offset(0),
                end: Utf8Offset(source.len()),
            }),
        }],
    };
    let identity = (file.path.clone(), "native-vdiff-layout".into());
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
    let mut observed = Vec::new();
    let mut expected = Vec::new();
    run_live_sources(
        vec![file],
        1,
        || {
            // SAFETY: Discovery and state access stay on the viewer's STA.
            // RedrawWindow completes pending paints without inventing input
            // or depending on a timer or desktop scheduling delay.
            unsafe {
                let mut frame = HWND::default();
                EnumThreadWindows(
                    GetCurrentThreadId(),
                    Some(own_frame),
                    LPARAM(&mut frame as *mut _ as isize),
                )
                .ok()
                .map_err(|error| error.to_string())?;
                if frame.is_invalid() {
                    return Err("native flicker fixture frame is missing".into());
                }
                let state = &*(GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State);
                SetWindowLongPtrW(frame, GWLP_WNDPROC, count_paints as *const () as isize);
                use windows::Win32::Graphics::Gdi::*;
                for theme in [shell::Theme::Dark, shell::Theme::Light] {
                    if state.theme.get() != theme {
                        SendMessageW(frame, WM_COMMAND, Some(WPARAM(shell::THEME)), None);
                    }
                    for mode in [shell::UNIFIED, shell::SPLIT] {
                        SendMessageW(frame, WM_COMMAND, Some(WPARAM(mode)), None);
                        RedrawWindow(
                            Some(frame),
                            None,
                            None,
                            RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
                        )
                        .ok()
                        .map_err(|error| error.to_string())?;
                        let settled = PAINTS.with(Cell::get);
                        // Exercise the first, second and third empty poll.
                        for _ in 0..3 {
                            state
                                .apply_live_adopt()
                                .map_err(|error| error.to_string())?;
                            RedrawWindow(Some(frame), None, None, RDW_ALLCHILDREN | RDW_UPDATENOW)
                                .ok()
                                .map_err(|error| error.to_string())?;
                            observed.push(PAINTS.with(Cell::get));
                            expected.push(settled);
                        }
                    }
                }
                SetWindowLongPtrW(frame, GWLP_WNDPROC, procedure as *const () as isize);
                PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                    .map_err(|error| error.to_string())
            }
        },
        |_| Ok(()),
        runtime,
    )
    .unwrap();
    assert!(
        expected
            .iter()
            .all(|(menu, columns)| *menu > 0 && *columns > 0),
        "the probe must observe real menu and column paints: {expected:?}"
    );
    assert_eq!(
        observed, expected,
        "empty live-source polls must preserve settled menu and column paint counts"
    );
}

#[test]
fn file_switch_preserves_menu_bar_without_redraw() {
    const WM_UAHDRAWMENU: u32 = 0x0091;
    thread_local! {
        static MENU_PAINTS: Cell<(usize, usize, usize)> = const { Cell::new((0, 0, 0)) };
    }

    // SAFETY: Replaces only this test frame's WndProc on its owning STA and forwards all messages.
    unsafe extern "system" fn count_menu_paints(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        MENU_PAINTS.with(|counts| {
            let (ncpaint, uah, draw_item) = counts.get();
            let is_menu_draw = message == WM_DRAWITEM
                && lparam.0 != 0
                && unsafe {
                    (*(lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT)).CtlType
                        == windows::Win32::UI::Controls::ODT_MENU
                };
            counts.set((
                ncpaint + usize::from(message == WM_NCPAINT),
                uah + usize::from(message == WM_UAHDRAWMENU),
                draw_item + usize::from(is_menu_draw),
            ));
        });
        unsafe { procedure(hwnd, message, wparam, lparam) }
    }

    // SAFETY: EnumThreadWindows supplies live HWNDs on this test's STA.
    unsafe extern "system" fn own_frame(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        unsafe {
            let mut name = [0; 64];
            let length = GetClassNameW(hwnd, &mut name);
            if String::from_utf16_lossy(&name[..length as usize]) == "SodaNativeReview" {
                *(data.0 as *mut HWND) = hwnd;
            }
        }
        true.into()
    }

    let _desktop = renderer_test_resource::ActiveDesktop::reserve().unwrap();
    let make_file = |path: &str, line: &str| TextFile {
        path: path.into(),
        status: None,
        notice: None,
        old: TextSnapshot::new("before\n".into()),
        new: TextSnapshot::new(format!("{line}\n")),
        rows: vec![
            soda_ui_contract::DisplayRow {
                kind: RowKind::Delete,
                old: Some(soda_ui_contract::SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(6),
                }),
                new: None,
            },
            soda_ui_contract::DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(soda_ui_contract::SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(line.len()),
                }),
            },
        ],
    };
    let mut settled = (0, 0, 0);
    let mut after_switch = (0, 0, 0);
    let mut selected_after_next = 0;
    let mut selected_after_prev = 1;
    run(
        vec![
            make_file("src/alpha.rs", "alpha_after"),
            make_file("src/beta.rs", "beta_after"),
        ],
        || unsafe {
            use windows::Win32::Graphics::Gdi::*;
            let mut frame = HWND::default();
            EnumThreadWindows(
                GetCurrentThreadId(),
                Some(own_frame),
                LPARAM(&mut frame as *mut _ as isize),
            )
            .ok()
            .map_err(|error| error.to_string())?;
            let state = &*(GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State);
            MENU_PAINTS.with(|counts| counts.set((0, 0, 0)));
            SetWindowLongPtrW(frame, GWLP_WNDPROC, count_menu_paints as *const () as isize);
            RedrawWindow(
                Some(frame),
                None,
                None,
                RDW_INVALIDATE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
            )
            .ok()
            .map_err(|error| error.to_string())?;
            settled = MENU_PAINTS.with(Cell::get);
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(NEXT_FILE_COMMAND)), None);
            selected_after_next = state.selected.get();
            SendMessageW(frame, WM_COMMAND, Some(WPARAM(PREVIOUS_FILE_COMMAND)), None);
            selected_after_prev = state.selected.get();
            RedrawWindow(Some(frame), None, None, RDW_ALLCHILDREN | RDW_UPDATENOW)
                .ok()
                .map_err(|error| error.to_string())?;
            after_switch = MENU_PAINTS.with(Cell::get);
            SetWindowLongPtrW(frame, GWLP_WNDPROC, procedure as *const () as isize);
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0))
                .map_err(|error| error.to_string())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(selected_after_next, 1);
    assert_eq!(selected_after_prev, 0);
    assert!(
        settled.0 > 0 && settled.2 > 0,
        "the probe must observe real initial menu bar painting: settled={settled:?}"
    );
    assert_eq!(
        after_switch, settled,
        "switching files must not redraw the top-level menu bar"
    );
}

#[test]
fn file_status_badge_respects_explicit_status_for_empty_and_notice_files() {
    let added_stub = TextFile {
        path: "Added.txt".into(),
        status: Some(soda_ui_contract::FileStatus::Added),
        notice: Some("Source unavailable".into()),
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(String::new()),
        rows: Vec::new(),
    };
    let deleted_stub = TextFile {
        path: "Deleted.txt".into(),
        status: Some(soda_ui_contract::FileStatus::Deleted),
        notice: Some("Source unavailable".into()),
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(String::new()),
        rows: Vec::new(),
    };
    let modified = TextFile {
        path: "Edited.txt".into(),
        status: Some(soda_ui_contract::FileStatus::Modified),
        notice: None,
        old: TextSnapshot::new("old\n".into()),
        new: TextSnapshot::new("new\n".into()),
        rows: Vec::new(),
    };
    assert_eq!(file_status_badge(&added_stub), ('A', RowKind::Insert));
    assert_eq!(file_status_badge(&deleted_stub), ('D', RowKind::Delete));
    assert_eq!(file_status_badge(&modified), ('M', RowKind::Insert));

    for (label, theme) in [("dark", shell::Theme::Dark), ("light", shell::Theme::Light)] {
        let added_color = file_status_color(theme, soda_ui_contract::FileStatus::Added);
        let modified_color = file_status_color(theme, soda_ui_contract::FileStatus::Modified);
        let deleted_color = file_status_color(theme, soda_ui_contract::FileStatus::Deleted);
        let r = added_color.0 & 0xff;
        let g = (added_color.0 >> 8) & 0xff;
        let b = (added_color.0 >> 16) & 0xff;
        assert!(g > r && g > b, "Added badge must be green in {label} theme");
        assert_ne!(added_color, modified_color);
        assert_ne!(added_color, deleted_color);
    }
}

#[test]
fn file_header_exposes_line_ending_conversion_without_source_noise() {
    let files = vec![TextFile {
        path: "SKILL.md".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new("same\n".into()),
        new: TextSnapshot::new("same\r\n".into()),
        rows: Vec::new(),
    }];
    let header = FileHeaderPresentation {
        files: &files,
        identities: &[],
        selected: &Cell::new(0),
    };
    assert_eq!(
        (header.title(), header.text()),
        (
            "SKILL.md [LF -> CRLF]".into(),
            "SKILL.md [LF -> CRLF]\nRead-only diff".into(),
        )
    );
}

#[test]
fn shell_status_keeps_action_diagnostics_with_a_source_error() {
    let mut fixture = recovery_fixture(w!("SodaStatusPublicationFixture")).unwrap();
    // SAFETY: The fixture owns this STATIC child until its frame is destroyed.
    fixture.state.action_label = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!(""),
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(fixture.state.frame),
            None,
            None,
            None,
        )
        .unwrap()
    };
    fixture
        .state
        .live_source_error
        .replace(Some("source read failure".into()));
    for message in [
        "Action refused: target changed.",
        "Action result: completed for preserved.txt.",
        "Confirm the current file action.",
    ] {
        fixture
            .state
            .action_status_message
            .replace(Some(message.into()));
        fixture.state.publish_shell_status().unwrap();
        let caption = fixture
            .state
            .action_edit_text(fixture.state.action_label)
            .unwrap();
        let (original, _) = caption
            .rsplit_once('\n')
            .expect("status includes footer metadata");
        assert_eq!(
            original,
            format!("Source error: source read failure\n{message}"),
            "source errors must not hide action results, refusals or prompts",
        );
    }
}

// Substitute only the HRESULT returned by a completed real Direct2D call.
// This is not a physical GPU-loss reproduction or a production fault hook.
struct RecoveryFixture {
    state: Box<State>,
    diagnostics: Rc<RefCell<Vec<String>>>,
    _frame: Frame,
    _classes: Classes,
    _apartment: Apartment,
    _desktop: renderer_test_resource::ActiveDesktop,
}

fn recovery_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
    recovery_fixture_visibility(name, true)
}

fn recovery_fixture_visibility(name: PCWSTR, show: bool) -> windows::core::Result<RecoveryFixture> {
    use soda_ui_contract::{DisplayRow, SourceLine};
    // SAFETY: Fixture owns STA/classes/windows/State in callback-safe drop order; no desktop input.
    unsafe {
        let desktop = renderer_test_resource::ActiveDesktop::reserve()?;
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let apartment = Apartment;
        let cleanup = Rc::new(RefCell::new(None));
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let mut classes = Classes(instance, Vec::new(), cleanup.clone());
        if RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: name,
            ..Default::default()
        }) == 0
        {
            return Err(windows::core::Error::from_thread());
        }
        classes.1.push(name);
        let frame = Frame(
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Recovery fixture"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                200,
                None,
                None,
                Some(instance),
                None,
            )?,
            cleanup,
        );
        let pane = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            name,
            w!("Diff"),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL,
            0,
            0,
            640,
            200,
            Some(frame.0),
            None,
            Some(instance),
            None,
        )?;
        let source = TextSnapshot::new("line\n".repeat(80));
        let rows = (0..80)
            .map(|index| {
                let line = SourceLine {
                    number: index + 1,
                    start: Utf8Offset(index * 5),
                    end: Utf8Offset((index + 1) * 5),
                };
                DisplayRow {
                    kind: RowKind::Context,
                    old: Some(line),
                    new: Some(line),
                }
            })
            .collect();
        let file = TextFile {
            path: "preserved.txt".to_owned(),
            status: None,
            notice: None,
            old: source.clone(),
            new: source,
            rows,
        };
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
        let diagnostics = Rc::new(RefCell::new(Vec::new()));
        let messages = diagnostics.clone();
        let (action_reply, action_results) = mpsc::channel();

        let state = Box::new(State {
            frame: frame.0,
            repository: None,
            files: RefCell::new(vec![file.clone(), file]),
            files_revision: Cell::new(1),
            selected: Cell::new(1),
            selected_change: Cell::new(None),
            split: Cell::new(true),
            tree: HWND::default(),
            tree_items: RefCell::new(Vec::new()),
            tree_rows: RefCell::new(Vec::new()),
            file_navigation: RefCell::new(Vec::new()),
            tree_change_edges: RefCell::new(CachedTreeChangeEdges::default()),
            toolbar: HWND::default(),
            control_tooltips: RefCell::new(None),
            pane_tooltip_text: RefCell::new(None),
            chrome: shell::Chrome::default(),
            all_lines: Cell::new(true),
            ignore_whitespace: Cell::new(false),
            show_whitespace: Cell::new(false),
            find: RefCell::new(crate::find_in_file::FindState::default()),
            suppress_find_input_change: Cell::new(false),
            reviewed: RefCell::new(crate::reviewed::ReviewedTracker::default()),
            original_rows: RefCell::new(Vec::new()),

            pending_focus: RefCell::new(None),
            status_footprint: RefCell::new(None),

            theme: Cell::new(shell::Theme::Dark),
            control_font: RefCell::new(None),
            pane,
            write,
            format,
            draw: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
            target: RefCell::new(None),
            test_render_target: RefCell::new(None),
            reported_live_presentation: Cell::new(None),
            recreating: Cell::new(false),
            diagnostic: Rc::new(move |message| {
                messages.borrow_mut().push(message.to_owned());
                Ok(())
            }),
            resize_fault: Cell::new(None),
            end_draw_fault: Cell::new(None),
            error: RefCell::new(None),
            presentation: Cell::new(7),
            layouts: RefCell::new(Rc::default()),
            measured_paint: RefCell::new(None),
            render_work: Cell::new(RenderWork::default()),
            folds: RefCell::new(FoldState::default()),
            fold_bounds: RefCell::new(Vec::new()),
            focused_fold: Cell::new(None),
            overview: RefCell::new(Overview::default()),
            anchor: Cell::new(Some((8, true))),
            active_side: Cell::new(true),
            sidebar_dips: Cell::new(Some(250.0)),
            autofit_sidebar_dips: Cell::new(None),
            last_change_position: RefCell::new("0 of 0".to_owned()),
            dragging_sidebar: Cell::new(None),
            visible: Arc::new(Mutex::new(VisibleSnapshot::default())),
            scroll_y: Cell::new(100),
            content_height: Cell::new(0),
            page_height: Cell::new(0),
            line_height: Cell::new(0),
            wheel_delta: Cell::new(30),
            dpi_x: Cell::new(96),
            dpi_y: Cell::new(96),
            live: None,
            source_combo: HWND::default(),
            source_bindings: RefCell::new(Vec::new()),
            source_entries: RefCell::new(Vec::new()),
            source_labels: RefCell::new(Vec::new()),
            source_selected_index: Cell::new(0),
            source_picker_popup: RefCell::new(None),
            action_popup: RefCell::new(None),
            blame_popup: RefCell::new(None),
            context_menu_row: Cell::new(None),
            live_source_identity: RefCell::new(SourceIdentity::Unspecified),
            live_binding_revision: Cell::new(0),
            live_inventory_revision: Cell::new(0),
            live_generation: Cell::new(0),
            live_active: RefCell::new(None),
            live_identities: RefCell::new(Vec::new()),
            live_loading: Cell::new(false),
            refresh_loading: Cell::new(false),
            refresh_spinner_phase: Cell::new(0),
            live_confirmed: RefCell::new(None),
            applying_adopt: Cell::new(false),
            pending_navigation: RefCell::new(None),
            pending_first_change: Cell::new(true),
            pending_change_edge: RefCell::new(None),
            frame_title: "sd vdiff".to_owned(),
            action_reply,
            action_results: RefCell::new(action_results),
            action_context: RefCell::new(None),
            action_open_owner: RefCell::new(None),
            action_in_flight: Cell::new(false),
            action_prompt: Cell::new(NativeActionPrompt::Assign),
            action_draft: RefCell::new(None),
            action_input: HWND::default(),
            action_line: HWND::default(),
            action_label: HWND::default(),
            action_status_message: RefCell::new(None),
            live_source_error: RefCell::new(None),
            action_apply: HWND::default(),
            action_cancel: HWND::default(),
            live_merge_files: RefCell::new(None),
            live_merge_transaction: RefCell::new(None),
            live_actions_enabled: Cell::new(false),
            merge_reference: HWND::default(),
            merge_chunk: HWND::default(),
            merge_stage_buttons: [HWND::default(); 8],
            merge_panes: [HWND::default(); 3],
            merge_preview: HWND::default(),
            suppress_merge_preview_change: Cell::new(false),
            conflict_draft: RefCell::new(None),
            review: {
                let (reply, results) = mpsc::channel();
                ReviewPanel {
                    blame_open: Cell::new(false),
                    owner: RefCell::new(None),
                    in_flight: Cell::new(false),
                    reply,
                    results: RefCell::new(results),
                    blame_text: HWND::default(),
                    blame_close: HWND::default(),
                    inline_threads: RefCell::new(Vec::new()),
                    open_note_count: Cell::new(0),
                    file_open_counts: RefCell::new(std::collections::HashMap::new()),
                    inline_revision: Cell::new(0),
                    composer: RefCell::new(None),
                    inline_edit: HWND::default(),
                    inline_edit_prev_proc: Cell::new(0),
                    inline_edit_rect_doc: Cell::new(None),
                    inline_hits: RefCell::new(Vec::new()),
                    hovered_gutter: Cell::new(None),
                }
            },
            last_normal_rect: Cell::new(None),
            focus_before_deactivation: Cell::new(pane),
            placement_saver: None,
        });
        SetWindowLongPtrW(pane, GWLP_USERDATA, &*state as *const State as isize);
        if show {
            let _ = ShowWindow(frame.0, SW_SHOWNOACTIVATE);
        }
        state.draw_rows()?;
        state
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection = Some(Selection {
            start: 8,
            end: 12,
            side: true,
            whole_source: false,
        });
        diagnostics.borrow_mut().clear();
        Ok(RecoveryFixture {
            state,
            diagnostics,
            _frame: frame,
            _classes: classes,
            _apartment: apartment,
            _desktop: desktop,
        })
    }
}

#[test]
fn scroll_stability_status_reservation_remeasures_geometry_and_fits_source_errors(
) -> windows::core::Result<()> {
    let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenStatusReservationInvalidation"))?;
    let state = &mut fixture.state;
    let _requests = source_runtime_for_state(state);

    state.resize(state.frame)?;
    let baseline = status_closure_geometry(state)?;
    let reasons = state
        .files
        .borrow()
        .iter()
        .filter_map(|file| file.notice.as_deref())
        .map(shell_status_message)
        .collect::<Vec<_>>()
        .join("\n");
    state.live_source_error.replace(Some(reasons.clone()));
    state.publish_command_state()?;
    let error = status_closure_geometry(state)?;
    assert_eq!(
        error, baseline,
        "full errors remain in details without changing native geometry"
    );
    assert!(state
        .action_edit_text(state.action_label)?
        .contains(&format!("Source error: {reasons}")));
    state.live_source_error.replace(None);
    state.publish_command_state()?;
    let ready = status_closure_geometry(state)?;
    assert_eq!((ready.0, ready.2, ready.3), (error.0, error.2, error.3));
    for (width, dpi) in [(900, 120), (1343, 144)] {
        let before = state.render_work.get().status_layouts;
        state.dpi_x.set(dpi);
        state.dpi_y.set(dpi);
        state.update_control_font(fixture._frame.1.clone())?;
        unsafe {
            MoveWindow(state.frame, 0, 0, width, 872, false)?;
        }
        state.resize(state.frame)?;
        let geometry = status_closure_geometry(state)?;
        let mut native = RECT::default();
        unsafe {
            GetClientRect(state.action_label, &mut native)?;
        }
        let cache = state.status_footprint.borrow();
        let cache = cache.as_ref().unwrap();
        let font = unsafe { SendMessageW(state.action_label, WM_GETFONT, None, None).0 };
        println!("scroll-stability-status-invalidation frame_width={width} dpi={dpi} status_width={} font={font} geometry={geometry:?} native_status_measures={before}->{}",
            native.right, state.render_work.get().status_layouts);
        assert_eq!(
            (cache.key.width, cache.key.dpi, cache.key.font),
            (native.right, (dpi, dpi), font)
        );
        assert!(geometry.0 >= geometry.1 && geometry.2 > 0 && geometry.3 > 0);
        assert!(state.render_work.get().status_layouts > before);
    }
    state.draw_rows()?;
    let mut outer = RECT::default();
    unsafe {
        GetWindowRect(state.frame, &mut outer)?;
    }
    let page = state.page_height.get();
    let line = state.line_height.get();
    state.set_scroll(line)?;
    for reduction in [line, 0] {
        unsafe {
            MoveWindow(
                state.frame,
                0,
                0,
                outer.right - outer.left,
                outer.bottom - outer.top - reduction,
                false,
            )?;
        }
        state.draw_rows()?;
        let mut info = SCROLLINFO {
            cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
            fMask: SIF_RANGE | SIF_PAGE | SIF_POS,
            ..Default::default()
        };
        unsafe {
            GetScrollInfo(state.pane, SB_VERT, &mut info)?;
        }
        let snapshot = state.visible.lock().unwrap();
        let (content, position, current_page) = (
            snapshot.content_height,
            snapshot.scroll_y,
            snapshot.page_height,
        );
        drop(snapshot);
        println!("scroll-stability-native-scroll reduction={reduction} native_page={} snapshot_page={current_page} native_max={} native_position={}",
            info.nPage, info.nMax, info.nPos);
        assert_eq!(
            (info.nPage, current_page),
            ((page - reduction) as u32, page - reduction)
        );
        assert_eq!((info.nMax, info.nPos), (content - 1, position));
    }
    let before_body_change = status_closure_geometry(state)?;
    let before_body_work = state.render_work.get().status_layouts;
    let changed = status_closure_descriptor(&state.files.borrow()[3], 1);
    state.files.borrow_mut()[3] = changed;
    state.publish_command_state()?;
    state.resize(state.frame)?;
    let cache = state.status_footprint.borrow();
    let cache = cache.as_ref().unwrap();
    assert_eq!(
        cache.height, before_body_change.1,
        "body versions cannot change the measured status row"
    );
    assert_eq!(state.render_work.get().status_layouts, before_body_work);
    let geometry = status_closure_geometry(state)?;
    assert!(geometry.0 >= geometry.1 && geometry.2 > 0 && geometry.3 > 0);
    Ok(())
}

#[test]
fn scroll_stability_height_only_resize_retains_source_layouts_and_updates_viewport(
) -> windows::core::Result<()> {
    let mut fixture = scroll_reset_rca_fixture(w!("SodaHiddenHeightResizeStability"))?;
    let state = &mut fixture.state;
    let _requests = source_runtime_for_state(state);

    state.resize(state.frame)?;
    state.draw_rows()?;
    assert!(
        state.render_work.get().painted_rows > 0,
        "first native paint must draw the measured viewport"
    );
    // Re-run resize after the initial draw populates change_position so narrow displays
    // (for example 1024x768) settle toolbar/sidebar width before height-only resizes begin.
    state.resize(state.frame)?;
    state.draw_rows()?;
    let mut outer = RECT::default();
    let mut client = RECT::default();
    unsafe {
        GetWindowRect(state.frame, &mut outer)?;
        GetClientRect(state.frame, &mut client)?;
    }
    let shrink = state.line_height.get();
    let mut stable = Vec::new();
    for (split, theme) in [(false, shell::Theme::Dark), (true, shell::Theme::Light)] {
        state.split.set(split);
        state.theme.set(theme);
        state.draw_rows()?;
        let before = state.render_work.get();
        let layouts = state.layouts.borrow().clone();
        let text = state.visible.lock().unwrap().text.clone();
        for reduction in [shrink, 0, shrink, 0] {
            unsafe {
                MoveWindow(
                    state.frame,
                    0,
                    0,
                    outer.right - outer.left,
                    outer.bottom - outer.top - reduction,
                    false,
                )?;
            }
            state.draw_rows()?;
            let mut pane = RECT::default();
            unsafe {
                GetClientRect(state.pane, &mut pane)?;
            }
            let snapshot = state.visible.lock().unwrap();
            let overview = state.overview.borrow();
            let paint = state.measured_paint.borrow().clone().unwrap();
            let work = state.render_work.get();
            let same = state
                .layouts
                .borrow()
                .iter()
                .zip(layouts.iter())
                .all(|(a, b)| a.layout.as_raw() == b.layout.as_raw())
                && state.layouts.borrow().len() == layouts.len();
            println!("scroll-stability-resize split={split} reduction={reduction} frame_client={} pane={} page={} overview_bottom={} paint_height={} paint_width={} layouts_same={same} before={before:?} after={work:?}",
                client.bottom - reduction, pane.bottom, snapshot.page_height,
                overview.bottom, paint.key.height, paint.key.width);
            assert_eq!(
                (
                    snapshot.page_height,
                    state.page_height.get(),
                    paint.key.height
                ),
                (pane.bottom, pane.bottom, pane.bottom as u32),
                "native, accessible and measured viewport geometry must follow the real height"
            );
            assert!(
                (overview.bottom + diff_layout::OVERVIEW_BOTTOM
                    - pane.bottom as f32 * 96.0 / state.dpi_y.get() as f32)
                    .abs()
                    < f32::EPSILON * pane.bottom as f32
            );
            assert_eq!(snapshot.text, text);
            stable.push((
                same,
                work.layouts == before.layouts,
                work.tokenizations == before.tokenizations,
                work.line_queries == before.line_queries,
            ));
        }
    }
    assert!(stable.iter().all(|entry| *entry == (true, true, true, true)),
        "height-only native resizes must retain source layouts, tokenization and native line boundaries: {stable:?}");
    Ok(())
}

fn scroll_reset_rca_fixture(name: PCWSTR) -> windows::core::Result<RecoveryFixture> {
    let fixture = status_closure_fixture(name)?;
    let state = &fixture.state;
    cached_scroll_source_workload(state);
    let plain = state.files.borrow().clone();
    let mut captured = plain[0].clone();
    captured.path = "docs/NATIVE-VDIFF.md".into();
    let captured = status_closure_descriptor(&captured, 0);
    let mut unavailable = plain[0].clone();
    unavailable.path = "windows/assets/refresh-muted-light.ico".into();
    let unavailable = status_closure_descriptor(&unavailable, 1);
    *state.files.borrow_mut() = vec![plain[0].clone(), captured, unavailable, plain[1].clone()];
    state.split.set(false);
    state.all_lines.set(true);
    state.wheel_delta.set(0);
    Ok(fixture)
}

fn scroll_reset_rca_adopt(
    state: &State,
    command: SourceLiveCommand,
    bodies: &[TextFile],
) -> SourceViewerAdopt {
    let SourceLiveCommand::Select {
        index,
        generation,
        file_identity,
        source_identity,
        binding_revision,
        inventory_revision,
    } = command
    else {
        panic!("expected the UI's actual source Select");
    };
    // Match live_select_source_adopt/live_presentation_files: only the
    // selected record is hydrated. Other descriptors are unavailable.
    let files = bodies
        .iter()
        .enumerate()
        .map(|(slot, file)| {
            if slot == index {
                file.clone()
            } else {
                status_closure_descriptor(file, 1)
            }
        })
        .collect();
    SourceViewerAdopt {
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
            active_file_identity: file_identity,
            file_identities: state.live_identities.borrow().clone(),
        },
        sources: Vec::new(),
        source_identity,
        bound_oid: None,
        pending_oid: None,
        binding_revision,
        inventory_revision,
    }
}

fn scroll_reset_rca_queue(state: &State, adopt: SourceViewerAdopt) {
    let Some(runtime) = state.live.as_ref() else {
        panic!("source runtime");
    };
    runtime.pending.lock().unwrap().push_back(adopt);
}

#[cfg(test)]
mod source_label_tests {
    use super::{format_source_entry_label, source_combo_entries, SourceIdentity};
    use soda_ui_contract::NativeSourceEntry;

    #[test]
    fn sidequest_source_has_its_own_binding_and_badge() {
        let entries = [NativeSourceEntry::new(
            "sidequest:local",
            "Sidequest: local",
        )];
        let (bindings, labels, selected) =
            source_combo_entries(&entries, &SourceIdentity::WorkingSet);
        assert_eq!(selected, 0);
        assert_eq!(labels[1], "Sidequest: local");
        assert_eq!(
            bindings[1],
            SourceIdentity::Sidequest {
                name: "local".into()
            }
        );
        assert_eq!(
            crate::picker::trigger_button_text(&entries, Some(0)).1,
            "Sidequest"
        );
    }

    #[test]
    fn formats_author_and_date_when_present_and_preserves_legacy_fallback() {
        let full = NativeSourceEntry {
            id: "abcdef1234567890".to_owned(),
            label: "Fix conflict guard".to_owned(),
            author: Some("Marcus Markiewicz".to_owned()),
            date: Some("2026-11-24".to_owned()),
        };
        assert_eq!(
            format_source_entry_label(&full),
            "abcdef12 · 2026-11-24 · Marcus Markiewicz — Fix conflict guard"
        );

        let date_only = NativeSourceEntry {
            id: "abcdef1234567890".to_owned(),
            label: "Date only".to_owned(),
            author: Some("   ".to_owned()),
            date: Some("2026-11-24".to_owned()),
        };
        assert_eq!(
            format_source_entry_label(&date_only),
            "abcdef12 · 2026-11-24 — Date only"
        );

        let legacy = NativeSourceEntry::new("abcdef1234567890", "Legacy entry");
        assert_eq!(format_source_entry_label(&legacy), "abcdef12 Legacy entry");

        let (bindings, labels, selected) = source_combo_entries(
            std::slice::from_ref(&full),
            &SourceIdentity::History {
                oid: full.id.clone(),
            },
        );
        assert_eq!(selected, 1);
        assert_eq!(bindings[0], SourceIdentity::WorkingSet);
        assert_eq!(labels[0], "Working set");
        assert_eq!(
            labels[1],
            "abcdef12 · 2026-11-24 · Marcus Markiewicz — Fix conflict guard"
        );
    }

    #[test]
    fn tree_rows_reflect_content_keyed_reviewed_state_and_clear_on_change() {
        use crate::reviewed::{ReviewedDiffOptions, ReviewedTracker};
        use soda_ui_contract::{
            DisplayRow, RowKind, SourceLine, TextFile, TextSnapshot, Utf8Offset,
        };

        let make = |path: &str, old: &str, new: &str| TextFile {
            path: path.to_owned(),
            status: None,
            notice: None,
            old: TextSnapshot::new(old.to_owned()),
            new: TextSnapshot::new(new.to_owned()),
            rows: vec![DisplayRow {
                kind: RowKind::Context,
                old: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(old.len()),
                }),
                new: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(new.len()),
                }),
            }],
        };

        let mut tracker = ReviewedTracker::default();
        let src = SourceIdentity::WorkingSet;
        let opts = ReviewedDiffOptions {
            all_lines: true,
            ignore_whitespace: false,
            show_whitespace: false,
        };
        let files_v1 = vec![
            make("src/a.rs", "old\n", "new\n"),
            make("src/b.rs", "old\n", "new\n"),
        ];
        let ids = vec![
            ("src/a.rs".to_owned(), "default".to_owned()),
            ("src/b.rs".to_owned(), "default".to_owned()),
        ];

        let key = ReviewedTracker::key_for(&src, "default", &files_v1[0], opts);
        assert!(tracker.toggle(key));

        let flags = tracker.file_flags(&src, &files_v1, &ids, opts);
        let rows = super::shell::tree_rows(&files_v1, &ids, &flags, "");
        assert!(rows
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && r.reviewed));
        assert!(rows
            .iter()
            .any(|r| r.file == Some(1) && r.label == "b.rs" && !r.reviewed));

        // Content edit invalidates the left-pane badge immediately.
        let files_v2 = vec![
            make("src/a.rs", "old\n", "edited\n"),
            make("src/b.rs", "old\n", "new\n"),
        ];
        let flags_v2 = tracker.file_flags(&src, &files_v2, &ids, opts);
        let rows_v2 = super::shell::tree_rows(&files_v2, &ids, &flags_v2, "");
        assert!(rows_v2
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && !r.reviewed));

        // Diff option change also clears the badge without mutating saved keys.
        let flags_ws = tracker.file_flags(
            &src,
            &files_v1,
            &ids,
            ReviewedDiffOptions {
                ignore_whitespace: true,
                ..opts
            },
        );
        let rows_ws = super::shell::tree_rows(&files_v1, &ids, &flags_ws, "");
        assert!(rows_ws
            .iter()
            .any(|r| r.file == Some(0) && r.label == "a.rs" && !r.reviewed));

        // Verify shell command IDs never collide across toolbar, search, and menu controls.
        let mut seen = std::collections::HashSet::new();
        for &(id, _) in super::shell::TOOLBAR {
            if id != 0 {
                assert!(seen.insert(id), "duplicate toolbar command id {id}");
            }
        }
        assert!(seen.insert(super::shell::SEARCH_FIELD));
        assert!(seen.insert(super::shell::CLEAR_SEARCH));
        assert!(seen.insert(super::shell::FIND_IN_FILE));
        assert!(seen.insert(super::shell::FIND_NEXT));
        assert!(seen.insert(super::shell::FIND_PREVIOUS));
        assert!(seen.insert(super::shell::FIND_CLOSE));
        assert!(seen.insert(super::shell::FIND_CASE));
        assert!(seen.insert(super::shell::FIND_FIELD));
        assert!(seen.insert(super::shell::FIND_INPUT));
        assert!(seen.insert(super::shell::FIND_STATUS));
    }

    #[test]
    fn parses_review_range_input_for_old_and_new_sides_and_rejects_invalid_ranges() {
        use soda_ui_contract::{NativeNoteRange, NativeNoteSide};

        assert_eq!(super::parse_review_range_input("  ", false).unwrap(), None);
        assert_eq!(
            super::parse_review_range_input("12", false).unwrap(),
            Some(NativeNoteRange {
                side: NativeNoteSide::New,
                start_line: 12,
                end_line: 12,
            })
        );
        assert_eq!(
            super::parse_review_range_input("4 - 9", true).unwrap(),
            Some(NativeNoteRange {
                side: NativeNoteSide::Old,
                start_line: 4,
                end_line: 9,
            })
        );
        assert!(super::parse_review_range_input("0-2", false).is_err());
        assert!(super::parse_review_range_input("9-4", true).is_err());
        assert!(super::parse_review_range_input("abc", false).is_err());
    }
}

mod part2;
mod part3;
mod part4;
use part2::*;
use part3::*;

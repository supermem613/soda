use super::*;

#[test]
fn click_in_unmeasured_main_area_is_not_fatal() -> Result<(), String> {
    with_renderer(|state| {
        state.files.borrow_mut().clear();
        state.layouts.replace(Rc::default());
        state.fold_bounds.borrow_mut().clear();
        state.overview.replace(Overview::default());
        {
            let mut visible = state.visible.lock().unwrap();
            visible.text.clear();
            visible.range = None;
            visible.rows.clear();
            visible.selection = None;
            visible.bodies.clear();
            visible.lines.clear();
        }
        let point = LPARAM(((100u32) | (100u32 << 16)) as isize);
        let result = state.pointer(WM_LBUTTONDOWN, WPARAM(0), point);
        assert!(
            result.is_ok(),
            "main-pane click outside published source geometry must be a no-op: {result:?}"
        );
        Ok(())
    })
}

#[test]
fn source_rectangles_clip_and_restore_after_scroll() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        state.all_lines.set(true);
        state.draw_rows()?;
        let (start, end) = {
            let layouts = state.layouts.borrow();
            let body = layouts
                .iter()
                .find(|run| run.selectable && run.side)
                .map(LayoutRun::body_bounds)
                .ok_or_else(|| invalid_text("visible source body is missing"))?;
            (body.start, body.start + "let ".len())
        };
        state.select(start, end, true)?;
        state.draw_rows()?;
        let presentation = state.presentation.get();
        let rectangles = |state: &State| -> windows::core::Result<Vec<f64>> {
            state.text_rectangles(presentation, start, end)
        };
        let initial = rectangles(state)?;
        let mut client = RECT::default();
        let mut origin = windows::Win32::Foundation::POINT::default();
        // SAFETY: These Win32 queries use the renderer's owned pane and stack outputs.
        unsafe {
            GetClientRect(state.pane, &mut client)?;
            windows::Win32::Graphics::Gdi::ClientToScreen(state.pane, &mut origin).ok()?;
        }
        assert!(
            !initial.is_empty() && initial.len().is_multiple_of(4),
            "visible source text must expose physical rectangle groups"
        );
        assert!(initial.as_chunks::<4>().0.iter().all(|rect| {
            rect[2] > 0.0
                && rect[3] > 0.0
                && rect[0] >= f64::from(origin.x)
                && rect[1] >= f64::from(origin.y)
                && rect[0] + rect[2] <= f64::from(origin.x + client.right)
                && rect[1] + rect[3] <= f64::from(origin.y + client.bottom)
        }));
        let max_scroll = state.max_scroll();
        assert!(
            max_scroll > 0,
            "source fixture must have a scrollable viewport"
        );
        state.set_scroll(max_scroll)?;
        state.draw_rows()?;
        assert!(
            rectangles(state)?.is_empty(),
            "source rectangles must disappear when their row is offscreen"
        );
        state.set_scroll(0)?;
        state.draw_rows()?;
        assert_eq!(
            rectangles(state)?,
            initial,
            "restoring the viewport must restore the same physical source geometry"
        );
        state.copy_selection()?;
        assert_eq!(
            native_clipboard_text(state.pane)?,
            "\tlet",
            "scroll restoration must preserve exact selected source"
        );
        Ok(())
    })
}

#[test]
fn sidebar_drag_preserves_selection_and_dpi_scale() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        state.draw_rows()?;
        let (start, end) = {
            let layouts = state.layouts.borrow();
            let body = layouts
                .iter()
                .find(|run| run.selectable && run.side)
                .map(LayoutRun::body_bounds)
                .ok_or_else(|| invalid_text("visible source body is missing"))?;
            (body.start, body.start + "\tlet".len())
        };
        state.select(start, end, true)?;
        state.draw_rows()?;
        let mut pane_before = RECT::default();
        let mut origin = windows::Win32::Foundation::POINT::default();
        // SAFETY: These geometry queries use the renderer's owned frame and pane.
        unsafe {
            GetWindowRect(state.pane, &mut pane_before)?;
            origin.x = pane_before.left;
            origin.y = pane_before.top;
            windows::Win32::Graphics::Gdi::ScreenToClient(state.frame, &mut origin).ok()?;
        }
        let scale = state.dpi_x.get() as f32 / 96.0;
        let delta = (80.0 * scale).round() as i32;
        let from = (origin.x - (3.0 * scale).round() as i32, origin.y + 20);
        let to = (from.0 + delta, from.1);
        let packed = |point: (i32, i32)| {
            LPARAM((point.0 as u16 as u32 | ((point.1 as u16 as u32) << 16)) as isize)
        };
        // SAFETY: Synchronous mouse messages target this fixture's owned frame.
        unsafe {
            SendMessageW(
                state.frame,
                WM_LBUTTONDOWN,
                Some(WPARAM(0)),
                Some(packed(from)),
            );
            SendMessageW(
                state.frame,
                WM_MOUSEMOVE,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(packed(to)),
            );
            SendMessageW(state.frame, WM_LBUTTONUP, Some(WPARAM(0)), Some(packed(to)));
        }
        let mut pane_after = RECT::default();
        let mut frame_before_dpi = RECT::default();
        let mut toolbar_before_dpi = RECT::default();
        // SAFETY: The same owned window handles remain live after the drag.
        unsafe {
            GetWindowRect(state.pane, &mut pane_after)?;
            GetWindowRect(state.frame, &mut frame_before_dpi)?;
            GetWindowRect(state.toolbar, &mut toolbar_before_dpi)?;
        }
        assert_eq!(pane_after.left - pane_before.left, delta);
        state.copy_selection()?;
        assert_eq!(
            native_clipboard_text(state.pane)?,
            "\tlet",
            "sidebar drag must preserve exact source selection"
        );
        let sidebar_dips = state
            .sidebar_dips
            .get()
            .ok_or_else(|| invalid_text("sidebar drag did not retain its width"))?;
        let suggested = RECT {
            right: frame_before_dpi.right + 100,
            bottom: frame_before_dpi.bottom + 100,
            ..frame_before_dpi
        };
        // SAFETY: WM_DPICHANGED reads the stack RECT during this synchronous call.
        unsafe {
            SendMessageW(
                state.frame,
                WM_DPICHANGED,
                Some(WPARAM(192 | (192 << 16))),
                Some(LPARAM((&suggested as *const RECT) as isize)),
            );
        }
        let mut pane_after_dpi = RECT::default();
        let mut toolbar_after_dpi = RECT::default();
        // SAFETY: DPI handling resizes the same owned pane and toolbar controls.
        unsafe {
            GetWindowRect(state.pane, &mut pane_after_dpi)?;
            GetWindowRect(state.toolbar, &mut toolbar_after_dpi)?;
        }
        assert_eq!(state.dpi_x.get(), 192);
        assert_eq!(
            state.sidebar_dips.get(),
            Some(sidebar_dips),
            "DPI change must retain the user's sidebar width in DIPs"
        );
        assert!(pane_after_dpi.left < pane_after_dpi.right);
        assert_eq!(
            toolbar_after_dpi.bottom - toolbar_after_dpi.top,
            (((toolbar_before_dpi.bottom - toolbar_before_dpi.top) as f32 / scale) * 2.0).round()
                as i32,
            "native toolbar height must scale from its measured prior geometry"
        );
        state.copy_selection()?;
        assert_eq!(
            native_clipboard_text(state.pane)?,
            "\tlet",
            "DPI change must preserve exact source selection"
        );
        assert!(
            state.error.borrow().is_none(),
            "native frame messages must not hide a resize or DPI error"
        );
        Ok(())
    })
}

#[test]
fn sidebar_drag_invalidates_previous_splitter_in_sidebar_gaps() -> Result<(), String> {
    with_renderer(|state| {
        use windows::Win32::Graphics::Gdi::*;
        let to_client_rect = |control: HWND| -> windows::core::Result<RECT> {
            // SAFETY: Owned child control and frame handles are live on this STA.
            unsafe {
                let mut rect = RECT::default();
                GetWindowRect(control, &mut rect)?;
                let mut top_left = windows::Win32::Foundation::POINT {
                    x: rect.left,
                    y: rect.top,
                };
                let mut bottom_right = windows::Win32::Foundation::POINT {
                    x: rect.right,
                    y: rect.bottom,
                };
                ScreenToClient(state.frame, &mut top_left).ok()?;
                ScreenToClient(state.frame, &mut bottom_right).ok()?;
                Ok(RECT {
                    left: top_left.x,
                    top: top_left.y,
                    right: bottom_right.x,
                    bottom: bottom_right.y,
                })
            }
        };
        // SAFETY: Flush any pending paints so the update region starts empty.
        unsafe {
            RedrawWindow(
                Some(state.frame),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
            )
            .ok()?;
        }
        let tree_before = to_client_rect(state.tree)?;
        let source_before = to_client_rect(state.chrome.source)?;
        let search_before = to_client_rect(state.chrome.search_field)?;
        let pane_before = to_client_rect(state.pane)?;
        let old_edge = tree_before.right - tree_before.left;
        let scale = state.dpi_x.get() as f32 / 96.0;
        let delta = (60.0 * scale).round() as i32;
        let from = (
            pane_before.left - (3.0 * scale).round() as i32,
            pane_before.top + 20,
        );
        let to = (from.0 + delta, from.1);
        let packed = |point: (i32, i32)| {
            LPARAM((point.0 as u16 as u32 | ((point.1 as u16 as u32) << 16)) as isize)
        };
        // SAFETY: Synchronous mouse drag against the owned frame.
        unsafe {
            SendMessageW(
                state.frame,
                WM_LBUTTONDOWN,
                Some(WPARAM(0)),
                Some(packed(from)),
            );
            SendMessageW(
                state.frame,
                WM_MOUSEMOVE,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(packed(to)),
            );
            SendMessageW(state.frame, WM_LBUTTONUP, Some(WPARAM(0)), Some(packed(to)));
        }
        let tree_after = to_client_rect(state.tree)?;
        let new_edge = tree_after.right - tree_after.left;
        assert_eq!(new_edge - old_edge, delta);
        let gaps = [
            ("top_gap", (source_before.top / 2).max(1)),
            (
                "source_to_search_gap",
                (source_before.bottom + search_before.top) / 2,
            ),
            (
                "search_to_tree_gap",
                (search_before.bottom + tree_before.top) / 2,
            ),
        ];
        // SAFETY: Inspect the frame's pending update region before any WM_PAINT runs.
        let missing: Vec<_> = unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            let _ = GetUpdateRgn(state.frame, region, false);
            let mut missing = Vec::new();
            for (name, y) in gaps {
                if !PtInRegion(region, old_edge, y).as_bool() {
                    missing.push((name, old_edge, y));
                }
                if !PtInRegion(region, new_edge, y).as_bool() {
                    missing.push((name, new_edge, y));
                }
            }
            let _ = DeleteObject(region.into());
            missing
        };
        assert!(
            missing.is_empty(),
            "dragging the sidebar splitter must invalidate both old ({old_edge}) and new ({new_edge}) splitter edges across all sidebar gaps; missing={missing:?}"
        );
        Ok(())
    })
}

#[test]
fn change_navigation_uses_the_selected_file_row_not_the_first_duplicate() -> Result<(), String> {
    with_renderer(|state| {
        // SAFETY: The owned frame receives only its existing scope and context commands on this STA.
        unsafe {
            SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::ALL)), None);
        }
        state.draw_rows()?;
        state.focus_file(1)?;
        state.draw_rows()?;
        state.selected_change.set(None);
        state.set_scroll(0)?;
        let expected = {
            let snapshot = state.visible.lock().unwrap();
            let row = snapshot
                .rows
                .iter()
                .find(|row| row.file == 1 && row.row_index == 39 && row.side)
                .unwrap();
            ((row.top * snapshot.pixels_per_dip).floor() as i32).min(state.max_scroll())
        };
        // SAFETY: The owned frame receives the actual toolbar command on this STA.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(NEXT_CHANGE_COMMAND)),
                None,
            );
        }
        assert_eq!(
            state.scroll_y.get(),
            expected,
            "the second file's duplicate row number and text cannot navigate to the first file"
        );
        Ok(())
    })
}

/// Windows gives the focus to the frame when the user switches back to the viewer.
#[test]
fn renderer_returns_the_focus_to_the_control_that_had_it() -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{WA_ACTIVE, WA_INACTIVE, WM_ACTIVATE};
    with_renderer(|state| {
        // SAFETY: The fixture owns the frame and its controls on this thread.
        unsafe {
            let switch_away_and_back = || {
                let away = WPARAM(WA_INACTIVE as usize);
                SendMessageW(state.frame, WM_ACTIVATE, Some(away), None);
                let _ = SetFocus(None);
                let back = WPARAM(WA_ACTIVE as usize);
                SendMessageW(state.frame, WM_ACTIVATE, Some(back), None);
                let _ = SetFocus(Some(state.frame));
                GetFocus()
            };
            assert_eq!(switch_away_and_back(), state.pane);
            for control in [state.chrome.search, state.pane] {
                let _ = SetFocus(Some(control));
                assert_eq!(GetFocus(), control);
                assert_eq!(switch_away_and_back(), control);
            }
        }
        Ok(())
    })
}

#[test]
fn renderer_native_context_input_reveals_exact_source_and_retains_theme_state() -> Result<(), String>
{
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        let source = state.files.borrow()[0].new.text().to_owned();
        state.draw_rows()?;
        let y = {
            let bounds = state.fold_bounds.borrow();
            (bounds[0].top + bounds[0].bottom) / 2.0
        };
        let y = (y * state.dpi_y.get() as f32 / 96.0).round() as i32;
        let x = ((diff_layout::OVERVIEW_GUTTER + diff_layout::CONTEXT_TEXT_LEFT)
            * state.dpi_x.get() as f32
            / 96.0)
            .round() as i32;
        // SAFETY: Native input and synchronous paint target this fixture's owned pane.
        unsafe {
            SendMessageW(
                state.pane,
                WM_LBUTTONDOWN,
                Some(WPARAM(0)),
                Some(LPARAM((x | y << 16) as isize)),
            );
            SendMessageW(
                state.pane,
                WM_LBUTTONUP,
                Some(WPARAM(0)),
                Some(LPARAM((x | y << 16) as isize)),
            );
            UpdateWindow(state.pane).ok()?;
        }
        assert!(state
            .visible_text()
            .contains("1   \tlet value_1 = \"世界 e\u{301}😀\"; // source 1"));
        assert_eq!(
            state.folds.borrow().expanded.as_slice(),
            std::slice::from_ref(&(0..29))
        );
        // SAFETY: The fixture owns the pane/frame and all commands run on its publishing STA.
        unsafe {
            SendMessageW(state.pane, WM_KEYDOWN, Some(WPARAM(0x0d)), None);
            UpdateWindow(state.pane).ok()?;
            SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
            UpdateWindow(state.pane).ok()?;
        }
        assert!(state
            .visible_text()
            .contains("80   \tlet value_80 = \"世界 e\u{301}😀\"; // source 80"));
        assert_eq!(state.folds.borrow().expanded, vec![0..29, 50..80]);
        state.set_scroll(state.max_scroll() / 2)?;
        state.select_all()?;
        let before = state
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection
            .ok_or_else(|| invalid_text("renderer fixture whole-source selection missing"))?;
        let position = state.scroll_y.get();
        // SAFETY: Theme dispatch and paint target the live fixture only.
        unsafe {
            SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::THEME)), None);
            UpdateWindow(state.pane).ok()?;
        }
        let after = state
            .visible
            .lock()
            .map_err(|e| invalid_text(e.to_string()))?
            .selection
            .ok_or_else(|| invalid_text("renderer fixture theme lost source selection"))?;
        assert_eq!(
            (after.start, after.end, after.side, after.whole_source),
            (before.start, before.end, before.side, before.whole_source)
        );
        assert_eq!(state.scroll_y.get(), position);
        assert_eq!(state.folds.borrow().expanded, vec![0..29, 50..80]);
        assert!(state.split.get());
        assert_eq!(state.files.borrow()[0].new.text(), source);
        state.copy_selection()?;
        assert_eq!(native_clipboard_text(state.pane)?, source);
        Ok(())
    })
}

#[test]
fn renderer_expansion_ownership_tracks_actual_file_and_source() -> Result<(), String> {
    with_renderer(|state| {
        state.draw_rows()?;
        state.expand_fold(0)?;
        // SAFETY: File navigation enters the fixture's live owned frame on the publishing STA.
        unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(NEXT_FILE_COMMAND)),
                None,
            );
            UpdateWindow(state.pane).ok()?;
        }
        assert_eq!(
            state.files.borrow()[state.selected.get()].path,
            "src/other.rs"
        );
        assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
        state.expand_fold(0)?;
        state.live_source_identity.replace(SourceIdentity::History {
            oid: "renderer-source-change".into(),
        });
        state.draw_rows()?;
        assert_eq!(state.fold_bounds.borrow()[0].range, 0..29);
        let owner = state.folds.borrow();
        assert_eq!(
            owner
                .owner
                .as_ref()
                .ok_or_else(|| invalid_text("renderer fixture fold owner missing"))?
                .source,
            SourceIdentity::History {
                oid: "renderer-source-change".into()
            }
        );
        Ok(())
    })
}

#[test]
fn renderer_overview_input_navigates_to_a_measured_change() -> windows::core::Result<()> {
    let mut fixture = recovery_fixture(w!("SodaRendererOverviewGuard"))?;
    let state = &mut fixture.state;
    // SAFETY: The native toolbar is a child of this fixture and copies its stack button definitions.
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
    state.files.borrow_mut()[1].rows[69].kind = RowKind::Insert;
    state.replace_presentation()?;
    for width in [640, 360] {
        // SAFETY: Resize only the fixture's owned child pane.
        unsafe { MoveWindow(state.pane, 0, 0, width, 200, false)? };
        for dpi in [96, 144] {
            state.dpi_x.set(dpi);
            state.dpi_y.set(dpi);
            for split in [true, false] {
                state.split.set(split);
                state.scroll_y.set(0);
                state.draw_rows()?;
                let snapshot = state
                    .visible
                    .lock()
                    .map_err(|e| invalid_text(e.to_string()))?;
                let expected = (snapshot
                    .rows
                    .iter()
                    .find(|r| r.row_index == 69)
                    .ok_or_else(|| invalid_text("renderer fixture change geometry missing"))?
                    .top
                    * snapshot.pixels_per_dip)
                    .floor() as i32;
                let expected = expected.min(state.max_scroll());
                drop(snapshot);
                let mut rect = RECT::default();
                // SAFETY: GetClientRect fills this stack RECT from the owned fixture pane.
                unsafe { GetClientRect(state.pane, &mut rect)? };
                // The approved overview lane is on the left. Its marker is 10..19 DIPs.
                let x = (14.0 * dpi as f32 / 96.0).round() as i32;
                let y = rect.bottom - (20.0 * dpi as f32 / 96.0).round() as i32;
                let target = state
                    .overview
                    .borrow()
                    .target(x as f32 * 96.0 / dpi as f32, y as f32 * 96.0 / dpi as f32);
                assert_eq!(
                    target.map(|target| target.row),
                    Some(69),
                    "overview point must resolve the measured change at width {width}, DPI {dpi}, split {split}"
                );
                state.pointer(WM_LBUTTONDOWN, WPARAM(0), LPARAM((x | y << 16) as isize))?;
                assert_eq!(state.scroll_y.get(), expected,
                    "overview input must follow actual change geometry at width {width}, DPI {dpi}, split {split}");
            }
        }
    }
    Ok(())
}

pub(super) fn recovery_events(diagnostics: &[String]) -> Vec<String> {
    diagnostics
        .iter()
        .filter(|message| message.starts_with("native Direct2D"))
        .cloned()
        .collect()
}

pub(super) fn assert_target_loss_recovers(name: PCWSTR, resize: bool) -> windows::core::Result<()> {
    let fixture = recovery_fixture(name)?;
    let state = &fixture.state;
    let old_target = state
        .target
        .borrow()
        .as_ref()
        .ok_or_else(|| invalid_text("fixture target missing"))?
        .clone();
    let files = state.files.borrow().clone();
    let source_identity = state.files.borrow()[1].new.text().as_ptr();
    let range = state
        .visible
        .lock()
        .map_err(|e| invalid_text(e.to_string()))?
        .range;
    // 0x8899000C is the documented D2DERR_RECREATE_TARGET contract, not a
    // value computed by the implementation.
    let loss = windows::core::HRESULT(0x8899000Cu32 as i32);
    if resize {
        state.resize_fault.set(Some(loss));
    } else {
        state.end_draw_fault.set(Some(loss));
    }
    let result = state.paint();
    assert!(
        result.is_ok(),
        "documented target loss must schedule a surviving repaint: {result:?}"
    );
    assert!(
        state.target.borrow().is_none(),
        "lost COM target must be discarded"
    );
    assert!(
        state.layouts.borrow().is_empty(),
        "lost frame measurements must be discarded"
    );
    let stage = if resize { "Resize" } else { "EndDraw" };
    assert_eq!(fixture.diagnostics.borrow().as_slice(), &[format!(
        "native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"
    )], "failed EndDraw is not a presented frame");
    // SAFETY: Query and update only this fixture's owned pane on its STA.
    unsafe {
        assert!(
            windows::Win32::Graphics::Gdi::GetUpdateRect(state.pane, None, false).as_bool(),
            "recovery must leave a real next WM_PAINT pending after EndPaint"
        );
        let _ = UpdateWindow(state.pane);
    }
    assert!(
        state.error.borrow().is_none(),
        "recreated paint must survive wndproc"
    );
    let target = state.target.borrow();
    assert_ne!(
        target
            .as_ref()
            .ok_or_else(|| invalid_text("recreated target missing"))?
            .as_raw(),
        old_target.as_raw()
    );
    assert!(
        !state.layouts.borrow().is_empty(),
        "next paint must rebuild measured rows"
    );
    assert_eq!(&*state.files.borrow(), &files);
    assert_eq!(state.files.borrow()[1].new.text().as_ptr(), source_identity);
    assert_eq!(
        recovery_events(&fixture.diagnostics.borrow()),
        [
            format!("native Direct2D {stage}: D2DERR_RECREATE_TARGET (0x8899000C); target discarded; repaint scheduled"),
            "native Direct2D EndDraw: recreated frame presented successfully".to_owned(),
        ]
    );
    assert_eq!(
        (
            state.selected.get(),
            state.split.get(),
            state.scroll_y.get()
        ),
        (1, true, 100)
    );
    assert_eq!(
        (
            state.presentation.get(),
            state.anchor.get(),
            state.wheel_delta.get()
        ),
        (7, Some((8, true)), 30)
    );
    let visible = state
        .visible
        .lock()
        .map_err(|e| invalid_text(e.to_string()))?;
    assert_eq!(visible.range, range);
    let selection = visible
        .selection
        .ok_or_else(|| invalid_text("preserved selection missing"))?;
    assert_eq!(
        (
            selection.start,
            selection.end,
            selection.side,
            selection.whole_source
        ),
        (8, 12, true, false)
    );
    Ok(())
}

#[test]
fn renderer_recovery_resize_preserves_source_selection_and_viewport() -> windows::core::Result<()> {
    assert_target_loss_recovers(w!("SodaRecoveryResizeTest"), true)
}

#[test]
fn renderer_recovery_end_draw_preserves_source_selection_and_viewport() -> windows::core::Result<()>
{
    assert_target_loss_recovers(w!("SodaRecoveryEndDrawTest"), false)
}

#[test]
fn renderer_recovery_unrelated_errors_retain_hresult_and_stage() -> windows::core::Result<()> {
    let fixture = recovery_fixture(w!("SodaRecoveryOtherErrorTest"))?;
    let state = &fixture.state;
    for resize in [true, false] {
        // E_ACCESSDENIED is unrelated to the documented target-loss code.
        let code = windows::core::HRESULT(0x80070005u32 as i32);
        let error = windows::core::Error::from(code);
        let stage = if resize { "Resize" } else { "EndDraw" };
        if resize {
            state.resize_fault.set(Some(code));
        } else {
            state.end_draw_fault.set(Some(code));
        }
        let actual = state.paint().unwrap_err();
        assert_eq!(actual.code(), code);
        assert_eq!(
            actual.message(),
            format!("native Direct2D {stage}: {error}")
        );
    }
    assert!(fixture.diagnostics.borrow().is_empty());
    Ok(())
}

#[test]
fn renderer_recovery_failed_recreated_frame_is_explicit_not_a_hot_loop() -> windows::core::Result<()>
{
    let fixture = recovery_fixture(w!("SodaRecoveryRepeatedLossTest"))?;
    let state = &fixture.state;
    let code = windows::core::HRESULT(0x8899000Cu32 as i32);
    state.end_draw_fault.set(Some(code));
    state.paint()?;
    state.end_draw_fault.set(Some(code));
    // SAFETY: Dispatch only the already-pending real repaint of this pane.
    unsafe {
        let _ = UpdateWindow(state.pane);
    }
    let expected = windows::core::Error::new(
        code,
        format!(
            "native Direct2D EndDraw: recreated frame failed: {}",
            windows::core::Error::from(code),
        ),
    )
    .to_string();
    let expected = format!("native message 0xf on {:?}: {expected}", state.pane);
    assert_eq!(state.error.borrow().as_deref(), Some(expected.as_str()));
    assert!(state.target.borrow().is_none());
    assert_eq!(fixture.diagnostics.borrow().len(), 1);
    // Clear a pending quit if present; this fixture does not run the
    // production message loop. The exact callback error above is the
    // positive fatal-path oracle, not a blocking wait for WM_QUIT.
    // SAFETY: Query/remove messages and update region only on the owning fixture STA.
    unsafe {
        let mut message = MSG::default();
        let _ = PeekMessageW(&mut message, None, WM_QUIT, WM_QUIT, PM_REMOVE);
        assert!(!windows::Win32::Graphics::Gdi::GetUpdateRect(state.pane, None, false).as_bool());
    }
    Ok(())
}

#[test]
fn renderer_recovery_success_rearms_later_independent_loss() -> windows::core::Result<()> {
    let fixture = recovery_fixture(w!("SodaRecoveryLaterLossTest"))?;
    let state = &fixture.state;
    for _episode in 0..2 {
        state
            .end_draw_fault
            .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
        state.paint()?;
        // SAFETY: Update only this fixture's pending pane paint on its STA.
        unsafe {
            let _ = UpdateWindow(state.pane);
        }
        assert!(state.error.borrow().is_none());
        assert!(!state.recreating.get());
    }
    let recovery_events = recovery_events(&fixture.diagnostics.borrow());
    assert_eq!(recovery_events.len(), 4);
    assert!(recovery_events.as_chunks::<2>().0.iter().all(|episode| {
        episode[0].contains("D2DERR_RECREATE_TARGET")
            && episode[1].contains("recreated frame presented successfully")
    }));
    Ok(())
}

#[test]
fn renderer_recovery_does_not_hide_draw_publication_failure() -> windows::core::Result<()> {
    let fixture = recovery_fixture(w!("SodaRecoveryPublicationErrorTest"))?;
    let state = &fixture.state;
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let _lock = match state.visible.lock() {
            Ok(lock) => lock,
            Err(error) => panic!("fixture unexpectedly already poisoned: {error}"),
        };
        panic!("test-only publication lock poison");
    }));
    state
        .end_draw_fault
        .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
    let error = state.paint().unwrap_err();
    assert_eq!(
        error.code(),
        windows::Win32::Foundation::E_FAIL,
        "unexpected draw publication error: {}",
        error.message()
    );
    assert_eq!(
        error.message(),
        "native cache visible snapshot update failed: poisoned lock: another task failed inside"
    );
    assert!(fixture.diagnostics.borrow().is_empty());
    Ok(())
}

#[test]
fn renderer_recovery_owned_log_failure_is_explicit() -> windows::core::Result<()> {
    let mut fixture = recovery_fixture(w!("SodaRecoveryLogErrorTest"))?;
    fixture.state.diagnostic = Rc::new(|_| Err("owned stderr write failed".to_owned()));
    fixture
        .state
        .end_draw_fault
        .set(Some(windows::core::HRESULT(0x8899000Cu32 as i32)));
    let error = fixture.state.paint().unwrap_err();
    assert_eq!(error.code(), windows::Win32::Foundation::E_FAIL);
    assert_eq!(
        error.message(),
        "native renderer diagnostic failed: owned stderr write failed"
    );
    assert!(fixture.state.target.borrow().is_none());
    Ok(())
}

#[test]
fn command_availability_follows_file_edges_and_source_selection() {
    assert_eq!(
        command_availability(2, 0, true, false),
        CommandAvailability {
            previous_file: false,
            next_file: true,
            copy: false,
            select_all: true,
            split: true,
        }
    );
    assert_eq!(
        command_availability(2, 1, true, false),
        CommandAvailability {
            previous_file: true,
            next_file: false,
            copy: false,
            select_all: true,
            split: true,
        }
    );
    assert!(command_availability(1, 0, true, true).copy);
    assert!(!command_availability(1, 0, false, true).select_all);
    assert!(!command_availability(1, 0, false, true).copy);
    assert!(!command_availability(0, 0, false, false).next_file);
}

#[test]
fn native_line_boundaries_follow_directwrite_wrap() -> windows::core::Result<()> {
    // One specification label. Half of its independently measured unwrapped
    // width is the wrap constraint, not a guessed pane size.
    let document = "1   AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let snapshot = TextSnapshot::new(document.to_owned());
    let utf16 = snapshot.utf16();
    // SAFETY: The test owns these DirectWrite objects and stack metric structs.
    let (oracle_layout, production_layout, wide_width) = unsafe {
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
        let unwrapped = write.CreateTextLayout(utf16, &format, f32::MAX, f32::MAX)?;
        let mut wide = DWRITE_TEXT_METRICS::default();
        unwrapped.GetMetrics(&mut wide)?;
        let max_width = wide.width / 2.0;
        let oracle_layout = write.CreateTextLayout(utf16, &format, max_width, f32::MAX)?;
        let production_layout = write.CreateTextLayout(utf16, &format, max_width, f32::MAX)?;
        (oracle_layout, production_layout, wide.width)
    };
    assert!(
        wide_width > 0.0,
        "independent unwrapped Consolas width must be measurable"
    );
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: Metrics output is this stack struct for the owned oracle layout.
    unsafe { oracle_layout.GetMetrics(&mut metrics)? };
    let count = usize::try_from(metrics.lineCount)
        .map_err(|error| invalid_text(format!("invalid oracle line count: {error}")))?;
    assert!(
        count >= 2,
        "half of the measured unwrapped width must wrap the specification label"
    );
    let mut lines = vec![DWRITE_LINE_METRICS::default(); count];
    let mut actual = 0u32;
    // SAFETY: The buffer length equals the measured line count.
    unsafe { oracle_layout.GetLineMetrics(Some(&mut lines), &mut actual)? };
    assert_eq!(actual as usize, count);
    let mut expected = vec![0];
    let mut utf16_end = 0usize;
    for line in lines {
        utf16_end = utf16_end
            .checked_add(line.length as usize)
            .ok_or_else(|| invalid_text("oracle line length overflowed"))?;
        expected.push(
            snapshot
                .to_utf8(Utf16Offset(utf16_end))
                .map_err(|error| invalid_text(error.to_string()))?
                .0,
        );
    }
    expected.dedup();
    assert_eq!(expected.last().copied(), Some(document.len()));
    assert_eq!(
        native_line_boundaries(document, &[(0, &production_layout, &snapshot)])?,
        expected,
        "native line ends must match an independent DirectWrite wrap of the same label"
    );
    Ok(())
}

#[test]
fn native_line_boundaries_attach_trailing_document_lf() -> windows::core::Result<()> {
    let first = "1   AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let second = "2 + B";
    let document = format!("{first}\n{second}");
    let first_snapshot = TextSnapshot::new(first.to_owned());
    let second_snapshot = TextSnapshot::new(second.to_owned());
    let first_utf16 = first_snapshot.utf16();
    let second_utf16 = second_snapshot.utf16();
    // SAFETY: The test owns these DirectWrite objects and stack metric structs.
    let (first_layout, second_layout, wrap_width) = unsafe {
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
        let unwrapped = write.CreateTextLayout(first_utf16, &format, f32::MAX, f32::MAX)?;
        let mut wide = DWRITE_TEXT_METRICS::default();
        unwrapped.GetMetrics(&mut wide)?;
        let wrap_width = wide.width / 2.0;
        (
            write.CreateTextLayout(first_utf16, &format, wrap_width, f32::MAX)?,
            write.CreateTextLayout(second_utf16, &format, wrap_width, f32::MAX)?,
            wrap_width,
        )
    };
    assert!(wrap_width > 0.0);
    let lines = native_line_boundaries(
        &document,
        &[
            (0, &first_layout, &first_snapshot),
            (first.len() + 1, &second_layout, &second_snapshot),
        ],
    )?;
    assert!(lines.len() >= 3);
    assert!(
        lines.contains(&(first.len() + 1)),
        "the last visual line of a label owns the following document LF"
    );
    assert_eq!(lines.last().copied(), Some(document.len()));
    Ok(())
}

#[test]
fn character_movement_from_inside_a_unit_uses_the_next_boundary() -> windows::core::Result<()> {
    let boundaries = [0, 4, 8];
    assert_eq!(moved_text_boundary(&boundaries, 1, 1)?, (4, 1));
    assert_eq!(moved_text_boundary(&boundaries, 1, -1)?, (0, -1));
    assert_eq!(moved_text_boundary(&boundaries, 1, 0)?, (1, 0));
    assert_eq!(moved_text_boundary(&boundaries, 4, i32::MAX)?, (8, 1));
    assert_eq!(moved_text_boundary(&boundaries, 4, i32::MIN)?, (0, -1));
    Ok(())
}

#[test]
fn native_word_boundaries_match_fixed_linguistic_oracle() -> windows::core::Result<()> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    let fixtures = [
        ("", &[][..]),
        (
            "Hello,  world!\tNext\n",
            &["Hello,  ", "world!\t", "Next\n"][..],
        ),
        ("--Hello world", &["--Hello ", "world"][..]),
        ("  Hello world  ", &["  Hello ", "world  "][..]),
        ("a\u{00a0}b c", &["a\u{00a0}", "b ", "c"][..]),
        ("a😀e\u{301}אב\tz", &["a😀", "e\u{301}אב\t", "z"][..]),
        (
            "1   a😀e\u{301}אב\tz\n2   क्ष\u{200e}",
            &["1   ", "a😀", "e\u{301}אב\t", "z\n", "2   ", "क्ष\u{200e}"][..],
        ),
        (
            "ไทยภาษา 中文日本語",
            &["ไทย", "ภาษา ", "中", "文", "日", "本", "語"][..],
        ),
        ("abcאבdef", &["abcאבdef"][..]),
        ("don't re-enter", &["don't ", "re-", "enter"][..]),
        ("., \t\n", &["., \t\n"][..]),
        ("go😀now", &["go😀", "now"][..]),
        ("e\u{301}lan", &["e\u{301}lan"][..]),
        ("one\r\ntwo", &["one\r\n", "two"][..]),
        ("ab\0cd", &["ab\0", "cd"][..]),
        (
            "\u{10400}\u{10428} \u{10401}",
            &["\u{10400}\u{10428} ", "\u{10401}"][..],
        ),
        (
            "\u{1d400}\u{1d41a} \u{1d401}",
            &["\u{1d400}\u{1d41a} ", "\u{1d401}"][..],
        ),
        (
            "\u{0915}\u{093f} \u{05e9}\u{05b8}\u{05c1}",
            &["\u{0915}\u{093f} ", "\u{05e9}\u{05b8}\u{05c1}"][..],
        ),
        ("😀 123 😀 456 !!", &["😀 123 😀 ", "456 !!"][..]),
        (" \t😀!!\n", &[" \t😀!!\n"][..]),
    ];
    for (input, units) in fixtures {
        let mut expected = vec![0usize];
        for unit in units {
            let end = expected.last().copied().unwrap() + unit.len();
            expected.push(end);
        }
        let actual = native_word_boundaries(input)?;
        assert_eq!(
            actual.as_ref(),
            expected.as_slice(),
            "fixture input {input:?}"
        );
    }
    Ok(())
}

#[test]
fn native_word_boundaries_accept_full_cli_schema_workload() -> windows::core::Result<()> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let _apartment = Apartment;
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("cli-reference.json");
    let contents = std::fs::read_to_string(&fixture)
        .map_err(|error| invalid_text(format!("read measured Word fixture: {error}")))?;
    let fixture: serde_json::Value = serde_json::from_str(&contents)
        .map_err(|error| invalid_text(format!("parse measured Word fixture: {error}")))?;
    let source = fixture["cases"]
        .as_array()
        .and_then(|cases| {
            cases
                .iter()
                .find(|case| case["args"] == serde_json::json!(["schema"]))
        })
        .and_then(|case| case["stdout"].as_str())
        .ok_or_else(|| invalid_text("measured Word schema fixture was missing"))?;
    // Keep at least the original measured workload as the schema grows.
    assert!(source.encode_utf16().count() >= 143_294);

    let boundaries = native_word_boundaries(source)?;
    assert_eq!(boundaries.first(), Some(&0));
    assert_eq!(boundaries.last(), Some(&source.len()));
    assert!(boundaries.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(boundaries
        .iter()
        .all(|&boundary| source.is_char_boundary(boundary)));
    Ok(())
}

#[test]
fn global_free_accepts_valid_moveable_block_with_stale_last_error() -> windows::core::Result<()> {
    use windows::Win32::Foundation::{SetLastError, WIN32_ERROR};
    use windows::Win32::System::Memory::{GlobalAlloc, GMEM_MOVEABLE};

    // Parent ctypes probe: GMEM_MOVEABLE, sizeof(DWORD)=4, seed LastError 5.
    let bytes = std::mem::size_of::<u32>();
    assert_eq!(bytes, 4);
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
        SetLastError(WIN32_ERROR(5));
        super::global_free(memory)?;
    }
    Ok(())
}

#[test]
fn gutter_plus_button_aligns_with_line_text_and_exposes_pane_tooltips() -> windows::core::Result<()>
{
    use soda_ui_contract::{DisplayRow, SourceLine};
    let fixture = recovery_fixture(w!("SodaGutterPlusAlignTest"))?;
    let mut lines = String::new();
    for i in 1..=1050 {
        if i == 1000 {
            lines.push_str(&"wrapped_content_token_".repeat(12));
            lines.push('\n');
        } else {
            lines.push_str(&format!("line {i}\n"));
        }
    }
    let snapshot = TextSnapshot::new(lines);
    let mut rows = Vec::new();
    let mut offset = 0usize;
    for (idx, chunk) in snapshot.text().split_inclusive('\n').enumerate() {
        let end = offset + chunk.len();
        let line = SourceLine {
            number: idx + 1,
            start: Utf8Offset(offset),
            end: Utf8Offset(end),
        };
        rows.push(DisplayRow {
            kind: RowKind::Context,
            old: Some(line),
            new: Some(line),
        });
        offset = end;
    }
    let file = TextFile {
        path: "src/long.rs".into(),
        old: snapshot.clone(),
        new: snapshot,
        rows,
        notice: None,
        status: None,
    };
    fixture.state.files.replace(vec![file]);
    fixture.state.selected.set(0);
    fixture.state.all_lines.set(true);
    fixture.state.split.set(false);
    fixture.state.scroll_y.set(0);
    fixture.state.paint()?;

    let measured = fixture
        .state
        .measured_paint
        .borrow()
        .clone()
        .expect("paint populates measured_paint");
    let target_row = measured
        .rows
        .iter()
        .find(|r| {
            matches!(
                r.kind,
                RowPaintKind::Source {
                    line_number: 1000,
                    ..
                }
            )
        })
        .expect("line 1000 row exists");
    let RowPaintKind::Source {
        column_x, gutters, ..
    } = &target_row.kind
    else {
        unreachable!()
    };
    let hover = fixture
        .state
        .gutter_plus_at(column_x + 5.0, target_row.top + 2.0)
        .expect("gutter_plus_at resolves line 1000");
    assert_eq!(hover.btn_right - hover.btn_left, GUTTER_PLUS_SIZE);
    assert_eq!(hover.btn_bottom - hover.btn_top, GUTTER_PLUS_SIZE);
    assert!(
        hover.btn_top >= target_row.top
            && hover.btn_bottom <= target_row.top + measured.line_text_height + 0.5,
        "gutter + button must stay centered on the first text line: btn=({},{}) row_top={} line_h={}",
        hover.btn_top,
        hover.btn_bottom,
        target_row.top,
        measured.line_text_height
    );
    let (first_gutter, first_left, _) = &gutters[0];
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: DirectWrite layout is owned by measured_paint.
    unsafe {
        first_gutter.GetMetrics(&mut metrics)?;
    }
    let first_digit_x = first_left + metrics.left;
    assert!(
        hover.btn_right + 4.0 <= first_digit_x,
        "gutter + button must clear 4-digit line numbers: btn_right={} first_digit_x={}",
        hover.btn_right,
        first_digit_x
    );
    assert_eq!(
        fixture
            .state
            .pane_button_tooltip_at(
                (hover.btn_left + hover.btn_right) * 0.5,
                (hover.btn_top + hover.btn_bottom) * 0.5,
                Some(hover),
            )
            .as_deref(),
        Some("Add an inline comment on line 1000.")
    );
    assert_eq!(
        fixture
            .state
            .pane_button_tooltip_at(column_x + 200.0, target_row.top + 4.0, Some(hover)),
        None
    );

    fixture.state.review.inline_hits.replace(vec![
        InlineHitTarget {
            left: 10.0,
            top: 10.0,
            right: 70.0,
            bottom: 36.0,
            action: InlineHitAction::Reply {
                thread_id: "t1".into(),
                side: soda_ui_contract::NativeNoteSide::New,
                anchor_line: Some(10),
            },
        },
        InlineHitTarget {
            left: 80.0,
            top: 10.0,
            right: 140.0,
            bottom: 36.0,
            action: InlineHitAction::Resolve("t1".into()),
        },
        InlineHitTarget {
            left: 150.0,
            top: 10.0,
            right: 210.0,
            bottom: 36.0,
            action: InlineHitAction::Abandon("t1".into()),
        },
        InlineHitTarget {
            left: 220.0,
            top: 10.0,
            right: 300.0,
            bottom: 36.0,
            action: InlineHitAction::CancelComposer,
        },
        InlineHitTarget {
            left: 310.0,
            top: 10.0,
            right: 420.0,
            bottom: 36.0,
            action: InlineHitAction::SubmitComposer,
        },
    ]);
    for (x, expected) in [
        (30.0, "Reply to this inline comment thread."),
        (100.0, "Mark this inline comment thread as resolved."),
        (170.0, "Delete this inline comment thread."),
        (250.0, "Discard this comment draft (Esc)."),
        (350.0, "Post this inline comment (Ctrl+Enter)."),
    ] {
        assert_eq!(
            fixture
                .state
                .pane_button_tooltip_at(x, 20.0, None)
                .as_deref(),
            Some(expected)
        );
    }
    Ok(())
}

#[test]
fn wm_copydata_never_writes_caller_path_and_is_disabled_without_test_probe(
) -> windows::core::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_SENTINEL_ID: AtomicU64 = AtomicU64::new(0);
    let fixture = recovery_fixture(w!("SodaCopyDataProbeTest"))?;
    let sequence = NEXT_SENTINEL_ID.fetch_add(1, Ordering::Relaxed);
    let sentinel = std::env::temp_dir().join(format!(
        "soda-copydata-sentinel-{}-{sequence}.txt",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sentinel);
    let wide: Vec<u16> = sentinel
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut copy = NativeCopyData {
        dw_data: 1,
        cb_data: (wide.len() * 2) as u32,
        lp_data: wide.as_ptr() as *mut c_void,
    };
    let result = unsafe {
        SendMessageW(
            fixture.state.pane,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM((&mut copy as *mut NativeCopyData) as isize)),
        )
    };
    assert_eq!(
        result.0, 0,
        "WM_COPYDATA without a valid reply HWND (or without test-probe) must return 0"
    );
    assert!(
        !sentinel.exists(),
        "WM_COPYDATA must never write to a caller-supplied file path"
    );
    #[cfg(not(feature = "test-probe"))]
    {
        let mut select_copy = NativeCopyData {
            dw_data: 5,
            cb_data: 0,
            lp_data: std::ptr::null_mut(),
        };
        let select_result = unsafe {
            SendMessageW(
                fixture.state.pane,
                WM_COPYDATA,
                Some(WPARAM(0)),
                Some(LPARAM((&mut select_copy as *mut NativeCopyData) as isize)),
            )
        };
        assert_eq!(
            select_result.0, 0,
            "default build without test-probe must ignore WM_COPYDATA source-select probe"
        );
    }
    Ok(())
}

#[test]
fn rebuild_file_tree_caches_change_edges_until_files_revision_changes() -> Result<(), String> {
    with_renderer(|state| {
        state.rebuild_file_tree()?;
        let initial = state.tree_change_edges.borrow().recomputations;
        assert!(initial >= 1);

        state.rebuild_file_tree()?;
        state.rebuild_file_tree()?;
        assert_eq!(
            state.tree_change_edges.borrow().recomputations,
            initial,
            "repeated tree rebuilds without file changes must reuse cached change edges"
        );

        state.bump_files_revision();
        state.rebuild_file_tree()?;
        assert_eq!(
            state.tree_change_edges.borrow().recomputations,
            initial + 1,
            "bumping files_revision must recompute cached change edges"
        );
        Ok(())
    })
}

/// Guards against Windows CI run 49040456978 where
/// `live_sta_source_notice_refresh_loading_shows_loading_notice` read stale
/// `VisibleSnapshot` text because `WM_COPYDATA` (`dw_data == 2`) preempted
/// low-priority `WM_PAINT` queued by `replace_presentation()`.
#[cfg(feature = "test-probe")]
#[test]
fn wm_copydata_visible_probe_flushes_pending_paint_without_masking_missing_invalidation(
) -> Result<(), String> {
    let initial_notice = "LIVE-SOURCE-NOTICE-ORACLE-D8F3";
    let loading_notice = "Loading — first.txt";
    let uninvalidated_notice = "UNINVALIDATED-NOTICE-SENTINEL";
    let notice_file = |notice: &str| TextFile {
        path: "first.txt".into(),
        status: None,
        notice: Some(notice.into()),
        old: TextSnapshot::new(String::new()),
        new: TextSnapshot::new(String::new()),
        rows: Vec::new(),
    };
    with_files_renderer(vec![notice_file(initial_notice)], None, |state| {
        let pid = std::process::id();
        // SAFETY: The fixture owns the pane on this STA and no Rust borrow spans paint dispatch.
        unsafe {
            UpdateWindow(state.pane).ok()?;
        }
        let initial_visible = soda_native_test_support::visible_text_for_pid(pid)?;
        assert!(
            initial_visible.contains(initial_notice),
            "initial visible probe must report the painted notice, got {initial_visible:?}"
        );

        *state.files.borrow_mut() = vec![notice_file(loading_notice)];
        state.bump_files_revision();
        state.replace_presentation()?;

        let pre_probe_snapshot = state
            .visible
            .lock()
            .map_err(|error| invalid_text(error.to_string()))?
            .text
            .clone();
        assert!(
            pre_probe_snapshot.contains(initial_notice),
            "replace_presentation must leave prior painted snapshot intact until WM_PAINT runs, got {pre_probe_snapshot:?}"
        );

        let loading_document = soda_native_test_support::document_text_for_pid(pid)?;
        assert!(
            loading_document.contains(loading_notice),
            "document probe must reflect the adopted loading notice, got {loading_document:?}"
        );

        let loading_visible = soda_native_test_support::visible_text_for_pid(pid)?;
        assert!(
            loading_visible.contains(loading_notice),
            "visible probe must flush pending WM_PAINT after replace_presentation, got {loading_visible:?}"
        );

        *state.files.borrow_mut() = vec![notice_file(uninvalidated_notice)];
        state.bump_files_revision();
        let uninvalidated_visible = soda_native_test_support::visible_text_for_pid(pid)?;
        assert!(
            uninvalidated_visible.contains(loading_notice)
                && !uninvalidated_visible.contains(uninvalidated_notice),
            "visible probe must not mask missing invalidation when no paint is queued, got {uninvalidated_visible:?}"
        );
        Ok(())
    })
}

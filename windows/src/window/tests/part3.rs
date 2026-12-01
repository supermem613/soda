use super::*;

#[test]
fn cached_scroll_reuses_real_measured_source_layouts_both_directions() -> windows::core::Result<()>
{
    let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenCachedScrollGuard"))?;
    let state = &fixture.state;
    cached_scroll_source_workload(state);
    let cold = std::time::Instant::now();
    state.draw_rows()?;
    let cold_elapsed = cold.elapsed();
    let retained: Vec<_> = state
        .layouts
        .borrow()
        .iter()
        .map(|run| run.layout.clone())
        .collect();
    let document_size = state.visible.lock().unwrap().text.len();
    let logical_rows = state.files.borrow()[state.selected.get()].rows.len();
    let positions = [state.max_scroll(), 0];
    let mut reused = Vec::new();
    for position in positions {
        let warm = std::time::Instant::now();
        state.set_scroll(position)?;
        state.draw_rows()?;
        let current = state.layouts.borrow();
        let same = current.len() == retained.len()
            && current
                .iter()
                .zip(&retained)
                .all(|(run, layout)| run.layout.as_raw() == layout.as_raw());
        reused.push(same);
        println!(
            "cached-scroll-workload files=1 logical_rows={logical_rows} measured_runs={} document_bytes={document_size} viewport_px=640x200 dpi=120 mode=split/all-lines cold_us={} scroll_us={} position={} range={:?} reused={same}",
            retained.len(), cold_elapsed.as_micros(), warm.elapsed().as_micros(),
            state.scroll_y.get(), state.visible.lock().unwrap().range,
        );
    }
    assert_eq!(
        reused,
        vec![true, true],
        "scroll must reuse the actual measured DirectWrite layouts in both directions"
    );
    Ok(())
}

#[test]
fn renderer_context_exposes_a_counted_expansion_target() -> windows::core::Result<()> {
    let fixture = recovery_fixture(w!("SodaRendererContextGuard"))?;
    let state = &fixture.state;
    state.files.borrow_mut()[1].rows[39].kind = RowKind::Insert;
    state.all_lines.set(false);
    assert!(
        state.visible_text().contains("29 unchanged lines"),
        "Changes must expose the actual omitted-context count, not silently drop source rows"
    );
    Ok(())
}

#[test]
fn cached_scroll_hidden_fixture_populates_canonical_toolbar_string_pool(
) -> windows::core::Result<()> {
    let fixture = cached_scroll_hidden_fixture(w!("SodaHiddenToolbarPool"))?;
    let toolbar = fixture.state.toolbar;
    // SAFETY: The test STA owns the child toolbar for the duration of these synchronous queries.
    unsafe {
        use windows::Win32::UI::Controls::{
            TBBUTTONINFOW, TBIF_TEXT, TB_BUTTONCOUNT, TB_GETBUTTONTEXTW, TB_SETBUTTONINFOW,
        };
        let count = SendMessageW(toolbar, TB_BUTTONCOUNT, None, None).0 as usize;
        assert_eq!(count, shell::TOOLBAR.len());
        for &(command, expected) in shell::TOOLBAR {
            if command == 0 || command == shell::FLEX_SPACE {
                continue;
            }
            let len = SendMessageW(toolbar, TB_GETBUTTONTEXTW, Some(WPARAM(command)), None).0;
            assert!(
                len >= 0,
                "toolbar button {command} must have an allocated comctl32 string-pool entry"
            );
            let mut buffer = vec![0u16; len as usize + 1];
            let copied = SendMessageW(
                toolbar,
                TB_GETBUTTONTEXTW,
                Some(WPARAM(command)),
                Some(LPARAM(buffer.as_mut_ptr() as isize)),
            )
            .0;
            assert_eq!(copied, len);
            assert_eq!(String::from_utf16_lossy(&buffer[..len as usize]), expected);
        }
        for text in ["1 / 1", "2 / 14", "12 / 120"] {
            let mut wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let info = TBBUTTONINFOW {
                cbSize: std::mem::size_of::<TBBUTTONINFOW>() as u32,
                dwMask: TBIF_TEXT,
                pszText: windows::core::PWSTR(wide.as_mut_ptr()),
                ..Default::default()
            };
            assert_ne!(
                SendMessageW(
                    toolbar,
                    TB_SETBUTTONINFOW,
                    Some(WPARAM(shell::CHANGE_POSITION)),
                    Some(LPARAM(&info as *const _ as isize)),
                )
                .0,
                0
            );
        }
    }
    Ok(())
}

pub(super) fn software_pixels(state: &State) -> windows::core::Result<Vec<u32>> {
    let mut rect = RECT::default();
    unsafe {
        GetClientRect(state.pane, &mut rect)?;
    }
    let width = rect.right as u32;
    let height = rect.bottom as u32;
    let info = windows::Win32::Graphics::Gdi::BITMAPINFO {
        bmiHeader: windows::Win32::Graphics::Gdi::BITMAPINFOHEADER {
            biSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: windows::Win32::Graphics::Gdi::BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let (memory, bitmap, previous, dib_pixels) = unsafe {
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
            DIB_RGB_COLORS,
        };
        let memory = CreateCompatibleDC(None);
        if memory.0.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let mut pixels = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
            Ok(bitmap) => bitmap,
            Err(error) => {
                DeleteDC(memory).ok()?;
                return Err(error);
            }
        };
        if pixels.is_null() {
            DeleteObject(bitmap.into()).ok()?;
            DeleteDC(memory).ok()?;
            return Err(windows::core::Error::from_thread());
        }
        let previous = SelectObject(memory, windows::Win32::Graphics::Gdi::HGDIOBJ(bitmap.0));
        if previous.0.is_null() {
            DeleteObject(bitmap.into()).ok()?;
            DeleteDC(memory).ok()?;
            return Err(windows::core::Error::from_thread());
        }
        (memory, bitmap, previous, pixels)
    };
    let render_result = (|| -> windows::core::Result<Vec<u32>> {
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: windows::Win32::Graphics::Direct2D::Common::D2D1_PIXEL_FORMAT {
                format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode:
                    windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: windows::Win32::Graphics::Direct2D::D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: windows::Win32::Graphics::Direct2D::D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target = unsafe { state.draw.CreateDCRenderTarget(&properties)? };
        unsafe {
            target.BindDC(memory, &rect)?;
        }
        state
            .test_render_target
            .replace(Some(target.cast::<ID2D1RenderTarget>()?));
        state.measured_paint.replace(None);
        state.draw_rows()?;
        // SAFETY: The DIB section owns this width*height*32 buffer until bitmap deletion.
        Ok(unsafe {
            std::slice::from_raw_parts(dib_pixels.cast::<u32>(), width as usize * height as usize)
                .to_vec()
        })
    })();
    drop(state.test_render_target.borrow_mut().take());
    let cleanup: windows::core::Result<()> = unsafe {
        use windows::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        let restore_failed = SelectObject(memory, previous).0.is_null();
        let delete_bitmap = DeleteObject(bitmap.into()).ok();
        let delete_memory = DeleteDC(memory).ok();
        if restore_failed {
            return Err(windows::core::Error::from_thread());
        }
        delete_bitmap?;
        delete_memory?;
        Ok(())
    };
    let pixels = render_result?;
    cleanup?;
    Ok(pixels)
}

#[test]
fn show_whitespace_paints_source_markers_to_a_d2d_dib() -> windows::core::Result<()> {
    let fixture = status_closure_fixture(w!("SodaWhitespacePixels"))?;
    let state = &fixture.state;
    *state.files.borrow_mut() = vec![whitespace_file("α😀\tb c\r\n\n", "α😀\tb c\r\n\n")];
    state.visible.lock().unwrap().selection = None;
    state.resize(state.frame)?;
    state.draw_rows()?;
    let plain = software_pixels(state)?;
    assert!(
        plain == software_pixels(state)?,
        "unchanged software source paint is deterministic"
    );
    // SAFETY: Only this fixture's owned frame receives the command.
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::SHOW_WHITESPACE)),
            None,
        );
    }
    let marked = software_pixels(state)?;
    let layouts = state.layouts.borrow();
    let run = layouts
        .iter()
        .find(|run| run.side && run.terminator == "\r\n")
        .unwrap();
    let scale_x = state.dpi_x.get() as f32 / 96.0;
    let scale_y = state.dpi_y.get() as f32 / 96.0;
    let mut pane = RECT::default();
    unsafe { GetClientRect(state.pane, &mut pane)? };
    // The fixture's tab and space follow three and five original UTF-16 units.
    let mut regions = Vec::new();
    for position in [3, 5] {
        let (mut x, mut y) = (0.0, 0.0);
        let mut hit = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            run.layout
                .HitTestTextPosition(position, false, &mut x, &mut y, &mut hit)?;
        }
        regions.push((run.x + x, run.y + y, hit.width, hit.height));
    }
    for run in layouts.iter().filter(|run| run.side) {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { run.layout.GetMetrics(&mut metrics)? };
        regions.push((
            run.x + metrics.widthIncludingTrailingWhitespace,
            run.y,
            run.height,
            run.height,
        ));
    }
    for (x, y, width, height) in regions {
        let left = (x * scale_x).floor() as usize;
        let right = ((x + width) * scale_x).ceil() as usize;
        let top = (y * scale_y).floor() as usize;
        let bottom = ((y + height) * scale_y).ceil() as usize;
        assert!(
            (top..bottom).any(|y| (left..right).any(|x| {
                let offset = y * pane.right as usize + x;
                plain[offset] != marked[offset]
            })),
            "each tab, space and line ending, including the empty line, has visible marker ink"
        );
    }
    drop(layouts);
    unsafe {
        SendMessageW(
            state.frame,
            WM_COMMAND,
            Some(WPARAM(shell::SHOW_WHITESPACE)),
            None,
        );
    }
    assert!(
        software_pixels(state)? == plain,
        "turning Show whitespace off restores the original paint"
    );
    Ok(())
}

#[test]
fn whitespace_controls_copy_exact_original_sources() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        let old = "let café = \"😀\";\r\n\tkeep();\r\n";
        let new = "let café=\"😀\";\n    keep();\n";
        *state.files.borrow_mut() = vec![whitespace_file(old, new)];
        state.selected.set(0);
        unsafe {
            for command in [
                shell::IGNORE_WHITESPACE,
                shell::SHOW_WHITESPACE,
                shell::SPLIT,
            ] {
                SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(command)), None);
            }
        }
        state.draw_rows()?;
        for (side, expected) in [(false, old), (true, new)] {
            state.active_side.set(side);
            state.select_all()?;
            state.copy_selection()?;
            assert_eq!(native_clipboard_text(state.pane)?, expected);
            let selection = state.visible.lock().unwrap().selection.map(|selection| {
                (
                    selection.start,
                    selection.end,
                    selection.side,
                    selection.whole_source,
                )
            });
            unsafe {
                SendMessageW(
                    state.frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::SHOW_WHITESPACE)),
                    None,
                );
            }
            state.draw_rows()?;
            state.copy_selection()?;
            assert_eq!(
                (
                    native_clipboard_text(state.pane)?,
                    state.visible.lock().unwrap().selection.map(|selection| {
                        (
                            selection.start,
                            selection.end,
                            selection.side,
                            selection.whole_source,
                        )
                    })
                ),
                (expected.to_owned(), selection),
                "marker repaint preserves selection and exact source copy"
            );
        }
        Ok(())
    })
}

#[test]
fn renderer_paints_reference_insert_fill_and_text_to_a_d2d_dib() -> windows::core::Result<()> {
    use soda_ui_contract::{DisplayRow, SourceLine};

    let fixture = recovery_fixture(w!("SodaRendererPixelOutput"))?;
    let state = &fixture.state;
    {
        let mut files = state.files.borrow_mut();
        let file = &mut files[1];
        file.old = TextSnapshot::new("version = \"1.0.17\"\n".into());
        file.new = TextSnapshot::new("version = \"1.0.12\"\n".into());
        file.rows = vec![
            DisplayRow {
                kind: RowKind::Delete,
                old: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(file.old.text().len()),
                }),
                new: None,
            },
            DisplayRow {
                kind: RowKind::Insert,
                old: None,
                new: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(file.new.text().len()),
                }),
            },
        ];
    }
    state.scroll_y.set(0);
    state.presentation.set(state.presentation.get() + 1);
    let mut rect = RECT::default();
    unsafe { GetClientRect(state.pane, &mut rect)? };
    let width = rect.right as u32;
    let height = rect.bottom as u32;
    let pixels = software_pixels(state)?;
    let paint = state
        .measured_paint
        .borrow()
        .clone()
        .ok_or_else(|| invalid_text("native test paint is absent"))?;
    let (column_x, column_width, top, bottom) = paint
        .rows
        .iter()
        .find_map(|row| match &row.kind {
            RowPaintKind::Source {
                kind: RowKind::Insert,
                column_x,
                column_width,
                ..
            } => Some((*column_x, *column_width, row.top, row.bottom)),
            _ => None,
        })
        .ok_or_else(|| invalid_text("native inserted source row is absent"))?;
    let scale_x = state.dpi_x.get() as f32 / 96.0;
    let scale_y = state.dpi_y.get() as f32 / 96.0;
    let offset = state.scroll_y.get() as f32 * 96.0 / state.dpi_y.get() as f32;
    let fill_x = ((column_x + column_width / 2.0) * scale_x).floor() as usize;
    let fill_y = (((top + bottom) / 2.0 - offset) * scale_y).floor() as usize;
    assert!(fill_x < width as usize && fill_y < height as usize);
    // The approved sketch specifies CSS #34311c for inserted rows.
    let expected_fill = 0x0034_311c;
    assert_eq!(
        pixels[fill_y * width as usize + fill_x] & 0x00ff_ffff,
        expected_fill,
        "the inserted source row must paint its reference fill"
    );
    let text_left = ((column_x + 8.0) * scale_x).floor() as usize;
    let text_right = ((column_x + column_width) * scale_x).ceil() as usize;
    let text_top = ((top - offset) * scale_y).floor() as usize;
    let text_bottom = ((bottom - offset) * scale_y).ceil() as usize;
    let text_pixels = (text_top..text_bottom)
        .map(|y| {
            pixels[y * width as usize + text_left..y * width as usize + text_right]
                .iter()
                .filter(|pixel| **pixel & 0x00ff_ffff != expected_fill)
                .count()
        })
        .sum::<usize>();
    assert!(
        text_pixels > 0,
        "the inserted source row must paint text over the reference fill"
    );
    let layouts = state.layouts.borrow();
    let mut word_pixels = Vec::new();
    for (side, text, fill) in [(false, "17", 0x0062_3039), (true, "12", 0x0057_5025)] {
        let run = layouts
            .iter()
            .find(|run| run.side == side && run.selectable)
            .expect("the replacement source side is painted");
        let start = run.start + run.body + run.text.text()[run.body..].find(text).unwrap();
        let hit = run.rectangles(start, start + text.len())?[0];
        let left = (hit.left * scale_x).ceil() as usize;
        let right = ((hit.left + hit.width) * scale_x).floor() as usize;
        let top = ((hit.top - offset) * scale_y).ceil() as usize;
        let bottom = ((hit.top + hit.height - offset) * scale_y).floor() as usize;
        word_pixels.push((top..bottom).any(|y| {
            pixels[y * width as usize + left..y * width as usize + right]
                .iter()
                .any(|pixel| pixel & 0x00ff_ffff == fill)
        }));
    }
    // Changed words use stronger red/amber fills than their source rows.
    assert_eq!(word_pixels, [true, true]);
    Ok(())
}

pub(super) fn with_renderer(
    check: impl FnOnce(&State) -> windows::core::Result<()>,
) -> Result<(), String> {
    with_source_renderer(None, check)
}

pub(super) fn with_source_renderer(
    live: Option<SourceRuntime>,
    check: impl FnOnce(&State) -> windows::core::Result<()>,
) -> Result<(), String> {
    use soda_ui_contract::{DisplayRow, SourceLine};
    let mut text = String::new();
    let mut rows = Vec::new();
    for number in 1..=80 {
        let start = text.len();
        text.push_str(&format!(
            "\tlet value_{number} = \"世界 e\u{301}😀\"; // source {number}\r\n"
        ));
        let span = SourceLine {
            number,
            start: Utf8Offset(start),
            end: Utf8Offset(text.len()),
        };
        rows.push(DisplayRow {
            kind: if number == 40 {
                RowKind::Insert
            } else {
                RowKind::Context
            },
            old: Some(span),
            new: Some(span),
        });
    }
    let file = TextFile {
        path: "src/demo.rs".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new(text.clone()),
        new: TextSnapshot::new(text),
        rows,
    };
    let mut other = file.clone();
    other.path = "src/other.rs".into();
    with_files_renderer(vec![file, other], live, check)
}

pub(super) fn with_files_renderer(
    files: Vec<TextFile>,
    live: Option<SourceRuntime>,
    check: impl FnOnce(&State) -> windows::core::Result<()>,
) -> Result<(), String> {
    unsafe extern "system" fn owned(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
        // SAFETY: EnumWindows lends the callback the caller-owned HWND output slot.
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut class = [0; 64];
            let length = GetClassNameW(hwnd, &mut class);
            if pid == std::process::id()
                && String::from_utf16_lossy(&class[..length as usize]) == "SodaNativeReview"
            {
                *(data.0 as *mut HWND) = hwnd;
            }
        }
        true.into()
    }
    let _desktop = renderer_test_resource::ActiveDesktop::reserve().map_err(|e| e.to_string())?;
    run_configured(
        "sd vdiff — captured review",
        files,
        // SAFETY: The callback locates only this process's frame and borrows its live STA State.
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(owned), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let pane = FindWindowExW(Some(frame), None, w!("SodaNativeDiffPane"), None)
                .map_err(|e| e.to_string())?;
            let state = GetWindowLongPtrW(pane, GWLP_USERDATA) as *const State;
            if state.is_null() {
                return Err("owned renderer state missing".into());
            }
            let result = check(&*state).map_err(|e| e.to_string());
            PostMessageW(Some(frame), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| e.to_string())?;
            result
        },
        |_| Ok(()),
        live,
        None,
        None,
    )
}

#[test]
fn initial_presentation_lands_on_the_first_measured_change() -> Result<(), String> {
    use soda_ui_contract::{DisplayRow, SourceLine};
    let mut text = String::new();
    let rows = (1..=80)
        .map(|number| {
            let start = text.len();
            text.push_str(&format!(
                "{number}: {}\n",
                "wide wrapped source context ".repeat(60)
            ));
            let span = SourceLine {
                number,
                start: Utf8Offset(start),
                end: Utf8Offset(text.len()),
            };
            DisplayRow {
                kind: if number == 40 {
                    RowKind::Insert
                } else {
                    RowKind::Context
                },
                old: Some(span),
                new: Some(span),
            }
        })
        .collect();
    let file = TextFile {
        path: "wrapped.txt".into(),
        status: None,
        notice: None,
        old: TextSnapshot::new(text.clone()),
        new: TextSnapshot::new(text),
        rows,
    };
    with_files_renderer(vec![file], None, |state| {
        let snapshot = state.visible.lock().unwrap();
        let first = snapshot
            .rows
            .iter()
            .find(|row| row.row_index == 39)
            .unwrap();
        let expected =
            ((first.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll());
        assert_eq!(snapshot.scroll_y, expected);
        Ok(())
    })
}

#[test]
fn change_buttons_cross_files_without_wrapping() -> Result<(), String> {
    with_renderer(|state| {
        state.files.borrow_mut()[1].rows[59].kind = RowKind::Insert;
        state.all_lines.set(true);

        state.draw_rows()?;
        let enabled = |command| unsafe {
            SendMessageW(
                state.toolbar,
                windows::Win32::UI::Controls::TB_ISBUTTONENABLED,
                Some(WPARAM(command)),
                None,
            )
            .0 != 0
        };
        let caption = |command| {
            let mut text = vec![0; "Next file: src/other.rs (Shift+F7)".encode_utf16().count() + 1];
            let mut info = windows::Win32::UI::Controls::TBBUTTONINFOW {
                cbSize: std::mem::size_of::<windows::Win32::UI::Controls::TBBUTTONINFOW>() as u32,
                dwMask: windows::Win32::UI::Controls::TBIF_TEXT,
                pszText: windows::core::PWSTR(text.as_mut_ptr()),
                cchText: text.len() as i32,
                ..Default::default()
            };
            // SAFETY: The fixture owns the toolbar and the output buffer for this synchronous query.
            unsafe {
                assert!(
                    SendMessageW(
                        state.toolbar,
                        windows::Win32::UI::Controls::TB_GETBUTTONINFOW,
                        Some(WPARAM(command)),
                        Some(LPARAM(&mut info as *mut _ as isize)),
                    )
                    .0 >= 0
                );
            }
            String::from_utf16_lossy(&text[..text.iter().position(|unit| *unit == 0).unwrap()])
        };
        state.selected_change.set(Some(39));
        state.publish_command_state()?;
        assert!(enabled(NEXT_CHANGE_COMMAND));
        assert_eq!(caption(NEXT_CHANGE_COMMAND), "Next file: src/other.rs (F7)");
        // SAFETY: All commands target the fixture's owned frame and toolbar.
        let command = |forward| unsafe {
            SendMessageW(
                state.frame,
                WM_COMMAND,
                Some(WPARAM(if forward {
                    NEXT_CHANGE_COMMAND
                } else {
                    PREVIOUS_CHANGE_COMMAND
                })),
                Some(LPARAM(state.toolbar.0 as isize)),
            );
        };
        command(true);
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (1, Some(39)),
            "the last change must continue at the next file's first change"
        );
        // SAFETY: The caret query borrows no native item or Rust state.
        let caret = unsafe {
            SendMessageW(
                state.tree,
                windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                Some(WPARAM(windows::Win32::UI::Controls::TVGN_CARET as usize)),
                None,
            )
        };
        assert_eq!(caret.0, state.tree_items.borrow()[1].0);
        assert!(state
            .action_edit_text(state.action_label)?
            .contains("src/other.rs"));
        assert_eq!(caption(NEXT_CHANGE_COMMAND), "Next change (F7)");
        assert!(enabled(PREVIOUS_CHANGE_COMMAND));
        command(true);
        assert_eq!(state.selected_change.get(), Some(59));
        assert!(enabled(PREVIOUS_CHANGE_COMMAND));
        command(true);
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (1, Some(59))
        );
        command(false);
        command(false);
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (0, Some(39)),
            "underflow must land at the previous file's last change"
        );
        command(false);
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (0, Some(39))
        );
        assert_eq!(state.error.borrow().as_ref(), None);
        Ok(())
    })?;

    Ok(())
}

#[test]
fn change_buttons_land_backward_after_live_adoption_and_yield_to_explicit_navigation(
) -> Result<(), String> {
    for line in [None, Some(70)] {
        let (runtime, requests) = source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            state.files.borrow_mut()[0].rows[59].kind = RowKind::Insert;
            let bodies = state.files.borrow().clone();
            state.rebuild_file_tree()?;
            state.all_lines.set(true);
            state.focus_file(1)?;
            let mut adopt = scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
            // The current native source actor hydrates the complete inventory.
            adopt.adopt.files = bodies.clone();
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            state.draw_rows()?;
            state.navigate_change(false)?;
            assert_eq!(state.selected.get(), 0);
            let mut adopt = scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
            adopt.adopt.files = bodies.clone();
            if let Some(line) = line {
                adopt.adopt.destination_line = Some(line);
                adopt.adopt.navigation_command_id = Some("explicit-cross-file-override".into());
                adopt.navigation_row = Some(line as usize - 1);
            }
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            state.draw_rows()?;
            state.complete_pending_navigation()?;
            state.draw_rows()?;
            let snapshot = state.visible.lock().unwrap();
            let row = snapshot
                .rows
                .iter()
                .find(|row| {
                    row.file == 0 && row.row_index == line.map_or(59, |line| line as usize - 1)
                })
                .unwrap();
            let expected =
                ((row.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll());
            assert_eq!(snapshot.scroll_y, expected, "explicit line {line:?}");
            if line.is_none() {
                assert_eq!(state.selected_change.get(), Some(59));
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn change_buttons_follow_filtered_hierarchy_and_skip_unchanged_files() -> Result<(), String> {
    with_renderer(|state| {
        let template = state.files.borrow()[0].clone();
        *state.files.borrow_mut() = [
            "src/first.rs",
            "other/changed.rs",
            "src/unchanged.rs",
            "src/last.rs",
        ]
        .into_iter()
        .map(|path| {
            let mut file = template.clone();
            file.path = path.into();
            if path == "src/unchanged.rs" {
                file.rows[39].kind = RowKind::Context;
            }
            file
        })
        .collect();
        state.rebuild_file_tree()?;
        state.replace_presentation()?;
        state.draw_rows()?;
        state.selected_change.set(Some(39));
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (3, Some(39)),
            "the next changed leaf is in the current folder, not the next inventory index"
        );
        state.navigate_file(false)?;
        assert_eq!(state.selected.get(), 2);
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (3, Some(39))
        );
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (1, Some(39))
        );
        // SAFETY: Only the fixture's owned search control receives this filter.
        unsafe { SetWindowTextW(state.chrome.search, w!("src"))? };
        state.rebuild_file_tree()?;
        state.focus_file(0)?;
        state.draw_rows()?;
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (3, Some(39))
        );
        state.navigate_change(true)?;
        assert_eq!(
            (state.selected.get(), state.selected_change.get()),
            (3, Some(39))
        );
        Ok(())
    })
}

#[test]
fn new_file_lands_on_first_change_before_next_and_previous_change() -> Result<(), String> {
    with_renderer(|state| {
        state.files.borrow_mut()[1].rows[59].kind = RowKind::Insert;
        state.all_lines.set(true);
        // SAFETY: Resize only the fixture's owned frame on its UI thread.
        unsafe {
            MoveWindow(state.frame, 0, 0, 1200, 400, false)?;
        }
        state.focus_file(1)?;
        state.draw_rows()?;
        let destination = |index| {
            let snapshot = state.visible.lock().unwrap();
            let row = snapshot
                .rows
                .iter()
                .find(|row| row.file == 1 && row.row_index == index)
                .unwrap();
            ((row.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll())
        };
        let expected = vec![destination(39), destination(59), destination(39)];
        let mut actual = vec![state.scroll_y.get()];
        state.navigate_change(true)?;
        actual.push(state.scroll_y.get());
        state.navigate_change(false)?;
        actual.push(state.scroll_y.get());
        assert_eq!(actual, expected);
        Ok(())
    })
}

#[test]
fn live_first_change_waits_for_body_and_yields_to_explicit_navigation() -> Result<(), String> {
    for line in [None, Some(70)] {
        let (runtime, requests) = source_runtime(0);
        with_source_renderer(Some(runtime), |state| {
            let bodies = state.files.borrow().clone();
            state.all_lines.set(true);
            // SAFETY: Resize only the fixture's owned frame on its UI thread.
            unsafe {
                MoveWindow(state.frame, 0, 0, 1200, 400, false)?;
            }
            state.focus_file(1)?;
            state.draw_rows()?;
            let mut adopt = scroll_reset_rca_adopt(state, requests.try_recv().unwrap(), &bodies);
            if let Some(line) = line {
                adopt.adopt.destination_line = Some(line);
                adopt.adopt.navigation_command_id = Some("explicit-first-change-override".into());
                adopt.navigation_row = Some(usize::try_from(line).unwrap() - 1);
            }
            scroll_reset_rca_queue(state, adopt);
            state.apply_live_adopt()?;
            state.draw_rows()?;
            state.complete_pending_navigation()?;
            state.draw_rows()?;
            state.complete_pending_navigation()?;
            state.draw_rows()?;
            let snapshot = state.visible.lock().unwrap();
            let row = snapshot
                .rows
                .iter()
                .find(|row| {
                    row.file == 1
                        && row.row_index == usize::try_from(line.unwrap_or(40)).unwrap() - 1
                })
                .unwrap();
            let expected =
                ((row.top * snapshot.pixels_per_dip).floor() as i32).clamp(0, state.max_scroll());
            assert_eq!(snapshot.scroll_y, expected, "explicit line {line:?}");
            Ok(())
        })?;
    }
    Ok(())
}

pub(super) fn source_runtime(selected: usize) -> (SourceRuntime, Receiver<SourceLiveCommand>) {
    let (commands, requests) = mpsc::channel();
    let identities = vec![
        ("src/demo.rs".to_owned(), "default".to_owned()),
        ("src/other.rs".to_owned(), "default".to_owned()),
    ];
    let runtime = SourceRuntime {
        generation: 1,
        commands,
        pending: std::sync::Arc::new(std::sync::Mutex::new(VecDeque::new())),
        active_file_identity: Some(identities[selected].clone()),
        file_identities: identities,
        sources: Vec::new(),
        source_identity: SourceIdentity::WorkingSet,
        bound_oid: None,
        binding_revision: 1,
        inventory_revision: 1,
    };
    (runtime, requests)
}

pub(super) fn native_clipboard_text(_pane: HWND) -> windows::core::Result<String> {
    Ok(TEST_CLIPBOARD_TEXT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone())
}

#[test]
fn select_all_copies_only_the_selected_file_source_side() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        state.draw_rows()?;
        state.focus_file(1)?;
        state.draw_rows()?;
        put_clipboard(state.pane, "clipboard before focused source selection")?;
        state.select_all()?;
        state.copy_selection()?;
        assert_eq!(
            native_clipboard_text(state.pane)?,
            state.files.borrow()[1].new.text(),
            "Ctrl+A is the exact focused-file source side, not the aggregate document"
        );
        Ok(())
    })
}

#[test]
fn split_line_ending_context_copies_exact_old_source() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    use soda_ui_contract::{DisplayRow, SourceLine};

    with_renderer(|state| {
        {
            let mut files = state.files.borrow_mut();
            let file = &mut files[0];
            file.old = TextSnapshot::new("same\n".into());
            file.new = TextSnapshot::new("same\r\n".into());
            file.rows = vec![DisplayRow {
                kind: RowKind::Context,
                old: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(5),
                }),
                new: Some(SourceLine {
                    number: 1,
                    start: Utf8Offset(0),
                    end: Utf8Offset(6),
                }),
            }];
        }

        state.all_lines.set(true);
        // SAFETY: Commands target the fixture's owned frame on its STA.
        unsafe {
            SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
        }
        state.draw_rows()?;
        state.active_side.set(false);
        state.select_all()?;
        state.copy_selection()?;
        assert_eq!(
            (
                state
                    .visible
                    .lock()
                    .unwrap()
                    .selection
                    .map(|selection| selection.side),
                native_clipboard_text(state.pane)?,
            ),
            (Some(false), "same\n".to_owned())
        );
        Ok(())
    })
}

#[test]
fn pointer_selection_and_unpressed_move_preserve_exact_unicode_source() -> Result<(), String> {
    let _clipboard = clipboard_test_guard();
    with_renderer(|state| {
        // SAFETY: The owned frame receives its existing split command on this STA.
        unsafe {
            SendMessageW(state.frame, WM_COMMAND, Some(WPARAM(shell::SPLIT)), None);
        }
        state.draw_rows()?;
        let span = "世界 e\u{301}😀";
        let scale_x = state.dpi_x.get() as f32 / 96.0;
        let scale_y = state.dpi_y.get() as f32 / 96.0;
        for side in [false, true] {
            for reverse in [false, true] {
                let (first, last) = {
                    let layouts = state.layouts.borrow();
                    let run = layouts
                        .iter()
                        .find(|run| {
                            run.side == side
                                && run.selectable
                                && run.text.text()[run.body..].contains(span)
                        })
                        .ok_or_else(|| invalid_text("selection source layout missing"))?;
                    let body = TextSnapshot::new(run.text.text()[run.body..].to_owned());
                    let start = body
                        .text()
                        .find(span)
                        .ok_or_else(|| invalid_text("selection fixture span missing"))?;
                    let end = start + span.len();
                    let start_utf16 = body
                        .to_utf16(Utf8Offset(start))
                        .map_err(|error| invalid_text(error.to_string()))?
                        .0;
                    let last_char_utf16 = body
                        .to_utf16(Utf8Offset(end - "😀".len()))
                        .map_err(|error| invalid_text(error.to_string()))?
                        .0;
                    let mut first_x = 0.0;
                    let mut first_y = 0.0;
                    let mut first_metrics = DWRITE_HIT_TEST_METRICS::default();
                    let mut last_x = 0.0;
                    let mut last_y = 0.0;
                    let mut last_metrics = DWRITE_HIT_TEST_METRICS::default();
                    // SAFETY: Both offsets address the retained source layout on this STA.
                    unsafe {
                        run.layout.HitTestTextPosition(
                            u32::try_from(start_utf16)
                                .map_err(|error| invalid_text(error.to_string()))?,
                            false,
                            &mut first_x,
                            &mut first_y,
                            &mut first_metrics,
                        )?;
                        run.layout.HitTestTextPosition(
                            u32::try_from(last_char_utf16)
                                .map_err(|error| invalid_text(error.to_string()))?,
                            false,
                            &mut last_x,
                            &mut last_y,
                            &mut last_metrics,
                        )?;
                    }
                    if first_metrics.width <= 0.0 || last_metrics.width <= 0.0 {
                        return Err(invalid_text("selection fixture glyph width is empty"));
                    }
                    let point = |x: f32, y: f32, width: f32, height: f32, fraction: f32| {
                        (
                            ((run.x + x + width * fraction) * scale_x).round() as i32,
                            ((run.y + y + height / 2.0) * scale_y).round() as i32,
                        )
                    };
                    let start_point = point(
                        first_x,
                        first_y,
                        first_metrics.width,
                        first_metrics.height,
                        0.25,
                    );
                    let end_point = point(
                        last_x,
                        last_y,
                        last_metrics.width,
                        last_metrics.height,
                        0.75,
                    );
                    if reverse {
                        (end_point, start_point)
                    } else {
                        (start_point, end_point)
                    }
                };
                let packed = |point: (i32, i32)| {
                    LPARAM(((point.0 as u16 as u32) | ((point.1 as u16 as u32) << 16)) as isize)
                };
                state.pointer(WM_LBUTTONDOWN, WPARAM(0), packed(first))?;
                state.pointer(WM_MOUSEMOVE, WPARAM(MK_LBUTTON.0 as usize), packed(last))?;
                state.pointer(WM_LBUTTONUP, WPARAM(0), packed(last))?;
                let selection = state
                    .visible
                    .lock()
                    .unwrap()
                    .selection
                    .ok_or_else(|| invalid_text("source selection was not retained"))?;
                assert_eq!(
                    selection.side, side,
                    "pointer selection must remain bound to its source column"
                );
                state.copy_selection()?;
                assert_eq!(
                    native_clipboard_text(state.pane)?,
                    span,
                    "pointer selection must preserve exact Unicode source in side {side}, reverse {reverse}"
                );
                state.pointer(WM_MOUSEMOVE, WPARAM(0), packed(first))?;
                let current =
                    state.visible.lock().unwrap().selection.ok_or_else(|| {
                        invalid_text("unpressed move cleared the source selection")
                    })?;
                assert_eq!(
                    (current.start, current.end, current.side,),
                    (selection.start, selection.end, selection.side,),
                    "an unpressed pointer move must retain the exact source endpoints"
                );
                state.copy_selection()?;
                assert_eq!(
                    native_clipboard_text(state.pane)?,
                    span,
                    "an unpressed pointer move must preserve the exact source selection in side {side}, reverse {reverse}"
                );
            }
        }
        Ok(())
    })
}

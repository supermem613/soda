use super::*;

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

/// A repaint must not show the field without its icon, because that is visible as a flicker.
#[test]
fn search_field_repaint_never_shows_the_field_without_its_icon() {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::Graphics::Gdi::*;
    let _desktop = test_resource::ActiveDesktop::reserve().unwrap();
    soda_windows::run(
        vec![fixture("src/alpha.rs")],
        || unsafe {
            let mut frame = HWND::default();
            EnumWindows(Some(own_frame), LPARAM(&mut frame as *mut _ as isize))
                .map_err(|e| e.to_string())?;
            let field = GetDlgItem(Some(frame), 87).map_err(|e| e.to_string())?;
            let repaint = || {
                RedrawWindow(Some(field), None, None, RDW_INVALIDATE | RDW_UPDATENOW)
                    .ok()
                    .map_err(|e| e.to_string())
            };
            repaint()?;
            let scale = windows::Win32::UI::HiDpi::GetDpiForWindow(frame) as f32 / 96.0;
            let left = (7.0 * scale).round() as i32;
            let right = (23.0 * scale).round() as i32;
            let mut client = windows::Win32::Foundation::RECT::default();
            GetClientRect(field, &mut client).map_err(|e| e.to_string())?;
            let dc = GetDC(Some(field));
            let background = GetPixel(dc, left - 2, client.bottom / 2);
            let icon = (left..right)
                .flat_map(|x| (0..client.bottom).map(move |y| (x, y)))
                .find(|(x, y)| {
                    y > &2 && *y < client.bottom - 3 && GetPixel(dc, *x, *y) != background
                });
            let (x, y) = icon.ok_or("the icon has no pixel")?;
            let expected = GetPixel(dc, x, y).0;
            ReleaseDC(Some(field), dc);

            let stop = AtomicBool::new(false);
            let window = field.0 as isize;
            let seen = std::thread::scope(|scope| {
                let reader = scope.spawn(|| {
                    let field = HWND(window as *mut _);
                    let mut seen = BTreeMap::new();
                    while !stop.load(Ordering::Acquire) {
                        let dc = GetDC(Some(field));
                        *seen.entry(GetPixel(dc, x, y).0).or_insert(0_u32) += 1;
                        ReleaseDC(Some(field), dc);
                    }
                    seen
                });
                let painted = (0..2_000).try_for_each(|_| repaint());
                stop.store(true, Ordering::Release);
                painted.map(|()| reader.join().expect("reader"))
            })?;
            assert!(
                seen.get(&expected).is_some_and(|count| *count > 100),
                "{seen:?}"
            );
            assert_eq!(
                seen.len(),
                1,
                "icon pixel must stay {expected:#08x}: {seen:x?}"
            );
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
    let _dpi = ThreadDpi::per_monitor_v2();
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
    let _dpi = ThreadDpi::per_monitor_v2();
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
    let _dpi = ThreadDpi::per_monitor_v2();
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

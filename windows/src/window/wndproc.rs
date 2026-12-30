use super::*;

pub(super) unsafe extern "system" fn inline_edit_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        let frame = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void);
        if vk == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 {
            if !frame.is_invalid() {
                let _ = PostMessageW(Some(frame), INLINE_EDIT_CANCEL_MSG, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        if vk == windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN.0
            && GetKeyState(VK_CONTROL.0 as i32) < 0
        {
            if !frame.is_invalid() {
                let _ = PostMessageW(Some(frame), INLINE_EDIT_SUBMIT_MSG, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
    }
    if message == WM_CHAR && (wparam.0 == 0x1b || wparam.0 == 0x0a) {
        return LRESULT(0);
    }
    let parent = GetParent(hwnd).unwrap_or_default();
    let prev = if !parent.is_invalid() {
        let ptr = GetWindowLongPtrW(parent, GWLP_USERDATA) as *const State;
        if !ptr.is_null() {
            (*ptr).review.inline_edit_prev_proc.get()
        } else {
            0
        }
    } else {
        0
    };
    if prev != 0 {
        let orig: WNDPROC = std::mem::transmute(prev);
        CallWindowProcW(orig, hwnd, message, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

pub(super) unsafe extern "system" fn find_edit_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT};
    let frame = HWND(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void);
    if message == WM_KEYDOWN {
        let vk = wparam.0 as u16;
        if vk == VK_ESCAPE.0 {
            if !frame.is_invalid() {
                SendMessageW(
                    frame,
                    WM_COMMAND,
                    Some(WPARAM(shell::FIND_CLOSE)),
                    Some(LPARAM(0)),
                );
            }
            return LRESULT(0);
        }
        if vk == VK_RETURN.0 {
            if !frame.is_invalid() {
                let command = if GetKeyState(VK_SHIFT.0 as i32) < 0 {
                    shell::FIND_PREVIOUS
                } else {
                    shell::FIND_NEXT
                };
                SendMessageW(frame, WM_COMMAND, Some(WPARAM(command)), Some(LPARAM(0)));
            }
            return LRESULT(0);
        }
    }
    if message == WM_SYSKEYDOWN
        && wparam.0 == 0x43
        && GetKeyState(VK_MENU.0 as i32) < 0
        && GetKeyState(VK_CONTROL.0 as i32) >= 0
    {
        if !frame.is_invalid() {
            SendMessageW(
                frame,
                WM_COMMAND,
                Some(WPARAM(shell::FIND_CASE)),
                Some(LPARAM(0)),
            );
        }
        return LRESULT(0);
    }
    if message == WM_CHAR && matches!(wparam.0, 0x0d | 0x0a | 0x1b) {
        return LRESULT(0);
    }
    if message == WM_SYSCHAR && matches!(wparam.0, 0x43 | 0x63) {
        return LRESULT(0);
    }
    let prev = if !frame.is_invalid() {
        let ptr = GetWindowLongPtrW(frame, GWLP_USERDATA) as *const State;
        if !ptr.is_null() {
            (*ptr).chrome.find_input_prev_proc.get()
        } else {
            0
        }
    } else {
        0
    };
    if prev != 0 {
        let orig: WNDPROC = std::mem::transmute(prev);
        CallWindowProcW(orig, hwnd, message, wparam, lparam)
    } else {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

pub(super) unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Userdata is installed after State initialization and cleared before frame destruction. All callbacks are on its STA.
        unsafe {
            use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODT_MENU};
            if message == WM_MEASUREITEM {
                let item = &mut *(lparam.0 as *mut MEASUREITEMSTRUCT);
                if item.CtlType == ODT_MENU {
                    if let Err(error) = shell::measure_menu(hwnd, item) {
                        eprintln!("native menu measurement failed: {error}");
                        PostQuitMessage(1);
                    }
                    return LRESULT(1);
                }
            }
            let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
            let theme = if pointer.is_null() {
                shell::Theme::Dark
            } else {
                (*pointer).theme.get()
            };
            if message == WM_MENUCHAR {
                match shell::menu_character(HMENU(lparam.0 as *mut c_void), wparam.0 as u16) {
                    Ok(result) => return result,
                    Err(error) => {
                        if !pointer.is_null() {
                            *(*pointer).error.borrow_mut() =
                                Some(format!("native menu mnemonic failed: {error}"));
                        }
                        eprintln!("native menu mnemonic failed: {error}");
                        PostQuitMessage(1);
                        return LRESULT(0);
                    }
                }
            }
            if message == WM_DRAWITEM {
                let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if item.CtlType == ODT_MENU {
                    if let Err(error) = shell::draw_menu(hwnd, item, theme.palette()) {
                        if !pointer.is_null() {
                            *(*pointer).error.borrow_mut() =
                                Some(format!("native menu drawing failed: {error}"));
                        }
                        eprintln!("native menu drawing failed: {error}");
                        PostQuitMessage(1);
                    }
                    return LRESULT(1);
                }
            }
            if !pointer.is_null()
                && hwnd == (*pointer).frame
                && matches!(message, WM_NCPAINT | WM_NCACTIVATE)
            {
                let result = DefWindowProcW(hwnd, message, wparam, lparam);
                if !GetMenu(hwnd).is_invalid() {
                    if let Err(error) = shell::draw_menu_border(hwnd, theme.palette()) {
                        *(*pointer).error.borrow_mut() =
                            Some(format!("native menu border paint failed: {error}"));
                        PostQuitMessage(1);
                    }
                }
                return result;
            }
            if message == WM_NCDESTROY {
                if !pointer.is_null() && hwnd == (*pointer).pane {
                    if let Err(error) = (*pointer).retire_visible() {
                        *(*pointer).error.borrow_mut() = Some(error.to_string());
                        PostQuitMessage(1);
                    }
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            } else if !pointer.is_null() {
                let state = &*pointer;
                if message == WM_TIMER && wparam.0 == REFRESH_SPINNER_TIMER_ID {
                    if let Err(error) = state.advance_refresh_spinner() {
                        *(*pointer).error.borrow_mut() =
                            Some(format!("native refresh spinner failed: {error}"));
                        PostQuitMessage(1);
                    }
                    return LRESULT(0);
                }
                #[cfg(feature = "test-probe")]
                if message == WM_COPYDATA && hwnd == state.pane && lparam.0 != 0 {
                    let copy = &*(lparam.0 as *const NativeCopyData);
                    if copy.dw_data == 5 {
                        let _ = state.select_source_index(wparam.0);
                        return LRESULT(1);
                    }
                    if matches!(copy.dw_data, 1..=4) {
                        let reply_hwnd = HWND(wparam.0 as *mut c_void);
                        if reply_hwnd.is_invalid() || !IsWindow(Some(reply_hwnd)).as_bool() {
                            return LRESULT(0);
                        }
                        let text = if copy.dw_data == 1 {
                            state.visible_text()
                        } else if copy.dw_data == 2 {
                            // WHY: Flush pending invalidation before reading VisibleSnapshot so WM_COPYDATA cannot preempt WM_PAINT; UpdateWindow is a no-op if uninvalidated.
                            let _ = UpdateWindow(state.pane);
                            let snapshot = match state.visible.lock() {
                                Ok(snapshot) => snapshot,
                                Err(_) => return LRESULT(0),
                            };
                            if let Some((start, end)) = snapshot.range {
                                let characters = snapshot.text.chars().collect::<Vec<_>>();
                                characters
                                    .get(start.min(characters.len())..end.min(characters.len()))
                                    .map(|slice| slice.iter().collect())
                                    .unwrap_or_else(|| snapshot.text.clone())
                            } else {
                                snapshot.text.clone()
                            }
                        } else if copy.dw_data == 3 {
                            state.source_labels.borrow().join("\n")
                        } else {
                            state
                                .source_labels
                                .borrow()
                                .get(state.source_selected_index.get())
                                .cloned()
                                .unwrap_or_default()
                        };
                        let bytes = text.as_bytes();
                        let cb_data = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
                        let reply = NativeCopyData {
                            dw_data: copy.dw_data,
                            cb_data,
                            lp_data: if cb_data == 0 {
                                std::ptr::null_mut()
                            } else {
                                bytes.as_ptr() as *mut c_void
                            },
                        };
                        let _ = SendMessageW(
                            reply_hwnd,
                            WM_COPYDATA,
                            Some(WPARAM(hwnd.0 as usize)),
                            Some(LPARAM((&reply as *const NativeCopyData) as isize)),
                        );
                        return LRESULT(1);
                    }
                }
                if message == WM_ERASEBKGND && hwnd == state.frame {
                    use windows::Win32::Graphics::Gdi::HDC;
                    let mut rect = RECT::default();
                    if GetClientRect(hwnd, &mut rect).is_ok() {
                        let dc = HDC(wparam.0 as *mut c_void);
                        let palette = state.theme.get().palette();
                        shell::fill(dc, &rect, palette.surface);
                        let mut sidebar = RECT::default();
                        let mut bar = RECT::default();
                        if GetWindowRect(state.tree, &mut sidebar).is_ok()
                            && GetWindowRect(state.toolbar, &mut bar).is_ok()
                        {
                            let mut bottom = windows::Win32::Foundation::POINT {
                                x: bar.left,
                                y: bar.bottom,
                            };
                            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                state.frame,
                                &mut bottom,
                            );
                            let edge = sidebar.right - sidebar.left;
                            let separator = (5.0 * state.dpi_x.get() as f32 / 96.0).round() as i32;
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge,
                                    right: edge + separator,
                                    ..rect
                                },
                                if state.theme.get() == shell::Theme::Dark {
                                    shell::rgb(17, 19, 21)
                                } else {
                                    shell::rgb(232, 235, 238)
                                },
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge,
                                    top: 0,
                                    right: edge + 1,
                                    bottom: rect.bottom,
                                },
                                palette.border,
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge + separator - 1,
                                    top: bottom.y - 1,
                                    right: rect.right,
                                    bottom: bottom.y,
                                },
                                palette.border,
                            );
                            shell::fill(
                                dc,
                                &RECT {
                                    left: edge + separator - 1,
                                    right: edge + separator,
                                    ..rect
                                },
                                palette.border,
                            );
                            if state.find.borrow().open && !state.chrome.find_field.is_invalid() {
                                let mut pane_rect = RECT::default();
                                if GetWindowRect(state.pane, &mut pane_rect).is_ok() {
                                    let mut pane_origin = windows::Win32::Foundation::POINT {
                                        x: pane_rect.left,
                                        y: pane_rect.top,
                                    };
                                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                        state.frame,
                                        &mut pane_origin,
                                    );
                                    if pane_origin.y > bottom.y {
                                        shell::fill(
                                            dc,
                                            &RECT {
                                                left: edge + separator - 1,
                                                top: pane_origin.y - 1,
                                                right: rect.right,
                                                bottom: pane_origin.y,
                                            },
                                            palette.border,
                                        );
                                    }
                                }
                            }
                            let mut status = RECT::default();
                            if GetWindowRect(state.action_label, &mut status).is_ok()
                                && state.action_draft.borrow().is_none()
                            {
                                let mut point = windows::Win32::Foundation::POINT {
                                    x: status.left,
                                    y: status.top,
                                };
                                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(
                                    state.frame,
                                    &mut point,
                                );
                                shell::fill(
                                    dc,
                                    &RECT {
                                        top: point.y,
                                        bottom: point.y + 1,
                                        ..rect
                                    },
                                    palette.border,
                                );
                            }
                        }
                        return LRESULT(1);
                    }
                }
                if matches!(
                    message,
                    WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN
                ) {
                    let dc = windows::Win32::Graphics::Gdi::HDC(wparam.0 as *mut c_void);
                    let control = HWND(lparam.0 as *mut _);
                    if message == WM_CTLCOLOREDIT
                        && (control == state.chrome.search
                            || (!state.chrome.find_input.is_invalid()
                                && control == state.chrome.find_input)
                            || (!state.review.inline_edit.is_invalid()
                                && control == state.review.inline_edit))
                    {
                        let palette = state.theme.get().palette();
                        windows::Win32::Graphics::Gdi::SetBkMode(
                            dc,
                            windows::Win32::Graphics::Gdi::OPAQUE,
                        );
                        return LRESULT(shell::control_color(
                            dc,
                            false,
                            shell::Palette {
                                surface: palette.background,
                                ..palette
                            },
                        ));
                    }
                    let brush = shell::control_color(
                        dc,
                        message != WM_CTLCOLOREDIT,
                        state.theme.get().palette(),
                    );
                    if [state.chrome.source, state.chrome.source_caption]
                        .contains(&HWND(lparam.0 as *mut _))
                    {
                        windows::Win32::Graphics::Gdi::SetTextColor(
                            dc,
                            state.theme.get().palette().muted,
                        );
                    } else if !state.chrome.find_status.is_invalid()
                        && control == state.chrome.find_status
                    {
                        let find = state.find.borrow();
                        let color = if !find.query.is_empty() && find.matches.is_empty() {
                            shell::rgb(220, 96, 96)
                        } else {
                            state.theme.get().palette().muted
                        };
                        windows::Win32::Graphics::Gdi::SetTextColor(dc, color);
                    }
                    return LRESULT(brush);
                }
                if message == WM_DRAWITEM {
                    let item = &*(lparam.0 as *const windows::Win32::UI::Controls::DRAWITEMSTRUCT);
                    if !state.source_combo.is_invalid() && item.hwndItem == state.source_combo {
                        let entries = state.source_entries.borrow();
                        let selected = state.source_selected_index.get();
                        let (title, badge) =
                            crate::picker::trigger_button_text(&entries, Some(selected));
                        let font = windows::Win32::Graphics::Gdi::HFONT(
                            SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                        );
                        let hot =
                            (item.itemState.0 & 0x0040) != 0 || (item.itemState.0 & 0x0001) != 0;
                        let open = state
                            .source_picker_popup
                            .borrow()
                            .as_ref()
                            .is_some_and(|p| p.is_visible());
                        crate::picker::draw_trigger_button(
                            item.hDC,
                            &item.rcItem,
                            &crate::picker::TriggerButtonDraw {
                                title: &title,
                                badge: &badge,
                                hot,
                                open,
                                dark: state.theme.get() == shell::Theme::Dark,
                                font,
                                dpi: state.dpi_x.get(),
                            },
                        );
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.chrome.search_field
                        || (!state.chrome.find_field.is_invalid()
                            && item.hwndItem == state.chrome.find_field)
                    {
                        use windows::Win32::Graphics::Gdi::*;
                        let palette = state.theme.get().palette();
                        let scale = state.dpi_x.get() as f32 / 96.0;
                        // WHY: Each GDI call is visible at once, so a repaint showed the field without
                        // its icon. One copy publishes the finished field.
                        let buffer = crate::dialogs::DoubleBuffer::new(
                            item.hDC,
                            item.rcItem.right,
                            item.rcItem.bottom,
                        );
                        let dc = buffer.as_ref().map_or(item.hDC, |buffer| buffer.dc());
                        shell::fill(dc, &item.rcItem, palette.surface);
                        let brush = SelectObject(dc, GetStockObject(DC_BRUSH));
                        let pen = SelectObject(dc, GetStockObject(DC_PEN));
                        SetDCBrushColor(dc, palette.background);
                        let focused = item.hwndItem == state.chrome.find_field
                            && windows::Win32::UI::Input::KeyboardAndMouse::GetFocus()
                                == state.chrome.find_input;
                        SetDCPenColor(
                            dc,
                            if focused {
                                palette.accent
                            } else {
                                palette.border
                            },
                        );
                        let radius = (6.0 * scale).round() as i32;
                        let _ = RoundRect(
                            dc,
                            item.rcItem.left,
                            item.rcItem.top,
                            item.rcItem.right,
                            item.rcItem.bottom,
                            radius,
                            radius,
                        );
                        SelectObject(dc, brush);
                        SelectObject(dc, pen);
                        shell::draw_icon(
                            dc,
                            &RECT {
                                left: (7.0 * scale).round() as i32,
                                right: (23.0 * scale).round() as i32,
                                ..item.rcItem
                            },
                            shell::SEARCH_ICON,
                            palette.muted,
                            state.theme.get(),
                            state.dpi_y.get(),
                        );
                        if let Some(buffer) = buffer {
                            buffer.blit();
                        }
                        return LRESULT(1);
                    }
                    if !state.chrome.find_case.is_invalid()
                        && [
                            state.chrome.find_case,
                            state.chrome.find_prev,
                            state.chrome.find_next,
                            state.chrome.find_close,
                        ]
                        .contains(&item.hwndItem)
                    {
                        use windows::Win32::Graphics::Gdi::*;
                        let palette = state.theme.get().palette();
                        let scale = state.dpi_x.get() as f32 / 96.0;
                        let pressed =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_SELECTED.0) != 0;
                        let disabled =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_DISABLED.0) != 0;
                        let focused =
                            (item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0) != 0;
                        let active_toggle = item.hwndItem == state.chrome.find_case
                            && state.find.borrow().case_sensitive;
                        let bg = if active_toggle || pressed {
                            palette.selected
                        } else {
                            palette.surface
                        };
                        let border_color = if active_toggle {
                            palette.accent
                        } else if focused || pressed {
                            palette.border
                        } else {
                            palette.surface
                        };
                        shell::fill(item.hDC, &item.rcItem, palette.surface);
                        let brush = SelectObject(item.hDC, GetStockObject(DC_BRUSH));
                        let pen = SelectObject(item.hDC, GetStockObject(DC_PEN));
                        SetDCBrushColor(item.hDC, bg);
                        SetDCPenColor(item.hDC, border_color);
                        let radius = (4.0 * scale).round() as i32;
                        let _ = RoundRect(
                            item.hDC,
                            item.rcItem.left,
                            item.rcItem.top,
                            item.rcItem.right,
                            item.rcItem.bottom,
                            radius,
                            radius,
                        );
                        SelectObject(item.hDC, brush);
                        SelectObject(item.hDC, pen);
                        let fg = if disabled {
                            palette.muted
                        } else if active_toggle {
                            palette.accent
                        } else {
                            palette.foreground
                        };
                        if item.hwndItem == state.chrome.find_case {
                            let font = HFONT(
                                SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _,
                            );
                            let previous = SelectObject(item.hDC, font.into());
                            SetBkMode(item.hDC, TRANSPARENT);
                            SetTextColor(item.hDC, fg);
                            let mut bounds = item.rcItem;
                            let mut label: Vec<u16> = "Aa".encode_utf16().collect();
                            DrawTextW(
                                item.hDC,
                                &mut label,
                                &mut bounds,
                                DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
                            );
                            SelectObject(item.hDC, previous);
                        } else {
                            let cx = (item.rcItem.left + item.rcItem.right) / 2;
                            let cy = (item.rcItem.top + item.rcItem.bottom) / 2;
                            let half = (4.0 * scale).round() as i32;
                            let stroke = (1.5 * scale).round().max(1.0) as i32;
                            let glyph_pen = CreatePen(PS_SOLID, stroke, fg);
                            let old_pen = SelectObject(item.hDC, glyph_pen.into());
                            if item.hwndItem == state.chrome.find_prev {
                                let _ = MoveToEx(item.hDC, cx - half, cy + half / 2, None);
                                let _ = LineTo(item.hDC, cx, cy - half / 2);
                                let _ = LineTo(item.hDC, cx + half, cy + half / 2);
                            } else if item.hwndItem == state.chrome.find_next {
                                let _ = MoveToEx(item.hDC, cx - half, cy - half / 2, None);
                                let _ = LineTo(item.hDC, cx, cy + half / 2);
                                let _ = LineTo(item.hDC, cx + half, cy - half / 2);
                            } else {
                                let _ = MoveToEx(item.hDC, cx - half, cy - half, None);
                                let _ = LineTo(item.hDC, cx + half + 1, cy + half + 1);
                                let _ = MoveToEx(item.hDC, cx + half, cy - half, None);
                                let _ = LineTo(item.hDC, cx - half - 1, cy + half + 1);
                            }
                            SelectObject(item.hDC, old_pen);
                            let _ = DeleteObject(glyph_pen.into());
                        }
                        if focused {
                            let _ = DrawFocusRect(item.hDC, &item.rcItem);
                        }
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.chrome.clear_search {
                        use windows::Win32::Graphics::Gdi::*;
                        shell::fill(
                            item.hDC,
                            &item.rcItem,
                            state.theme.get().palette().background,
                        );
                        let font =
                            HFONT(SendMessageW(item.hwndItem, WM_GETFONT, None, None).0 as *mut _);
                        let previous = SelectObject(item.hDC, font.into());
                        SetBkMode(item.hDC, TRANSPARENT);
                        SetTextColor(item.hDC, shell::rgb(220, 53, 69));
                        let mut bounds = item.rcItem;
                        let mut metrics = TEXTMETRICW::default();
                        let mut glyph = GLYPHMETRICS::default();
                        let transform = MAT2 {
                            eM11: FIXED { value: 1, fract: 0 },
                            eM22: FIXED { value: 1, fract: 0 },
                            ..Default::default()
                        };
                        // Center the visible X, not the font cell and its descent.
                        let alignment = if GetTextMetricsW(item.hDC, &mut metrics).as_bool()
                            && GetGlyphOutlineW(
                                item.hDC,
                                'X' as u32,
                                GGO_METRICS,
                                &mut glyph,
                                0,
                                None,
                                &transform,
                            ) != GDI_ERROR as u32
                        {
                            bounds.top += (bounds.bottom - bounds.top - glyph.gmBlackBoxY as i32)
                                / 2
                                - (metrics.tmAscent - glyph.gmptGlyphOrigin.y);
                            DT_TOP
                        } else {
                            DT_VCENTER
                        };
                        DrawTextW(
                            item.hDC,
                            &mut [b'X' as u16],
                            &mut bounds,
                            DT_SINGLELINE | DT_CENTER | alignment | DT_NOPREFIX,
                        );
                        SelectObject(item.hDC, previous);
                        if item.itemState.0 & windows::Win32::UI::Controls::ODS_FOCUS.0 != 0 {
                            let _ = DrawFocusRect(item.hDC, &item.rcItem);
                        }
                        return LRESULT(1);
                    }
                    if item.hwndItem == state.action_label {
                        match state.action_edit_text(state.action_label) {
                            Ok(text) => {
                                let font = windows::Win32::Graphics::Gdi::HFONT(
                                    SendMessageW(state.action_label, WM_GETFONT, None, None).0
                                        as *mut _,
                                );
                                let footer = if state.action_draft.borrow().is_none() {
                                    match state.footer_presentation() {
                                        Ok(footer) => Some(footer),
                                        Err(error) => {
                                            *state.error.borrow_mut() =
                                                Some(format!("native footer paint: {error}"));
                                            PostQuitMessage(1);
                                            return LRESULT(1);
                                        }
                                    }
                                } else {
                                    None
                                };
                                let counts_font = state
                                    .chrome
                                    .mono_font
                                    .borrow()
                                    .as_ref()
                                    .map_or(font, |font| font.0);
                                shell::draw_status(
                                    item,
                                    &text,
                                    font,
                                    counts_font,
                                    state.theme.get(),
                                    footer.as_ref(),
                                );
                            }
                            Err(error) => {
                                *state.error.borrow_mut() =
                                    Some(format!("native status paint: {error}"));
                                PostQuitMessage(1);
                            }
                        }
                        return LRESULT(1);
                    }
                }
                if message == WM_NOTIFY {
                    use windows::Win32::UI::Controls::*;
                    let header = &*(lparam.0 as *const NMHDR);
                    if header.code == NM_CUSTOMDRAW {
                        if header.hwndFrom == state.toolbar {
                            let position = state.change_position();
                            return LRESULT(shell::toolbar_draw(
                                &*(lparam.0 as *const NMCUSTOMDRAW),
                                shell::ToolbarDrawState {
                                    all: state.all_lines.get(),
                                    split: state.split.get(),
                                    ignore_whitespace: state.ignore_whitespace.get(),
                                    show_whitespace: state.show_whitespace.get(),
                                    reviewed: state.selected_is_reviewed(),
                                    open_note_count: state.review.open_note_count.get(),
                                    position: &position,
                                    live: state.live.is_some(),
                                    refresh_loading: state.refresh_loading.get(),
                                    refresh_spinner_phase: state.refresh_spinner_phase.get(),
                                    theme: state.theme.get(),
                                },
                            ));
                        }
                        if header.hwndFrom == state.tree {
                            let draw = &mut *(lparam.0 as *mut NMTVCUSTOMDRAW);
                            if draw.nmcd.dwDrawStage == CDDS_PREPAINT {
                                return LRESULT(CDRF_NOTIFYITEMDRAW as isize);
                            }
                            if draw.nmcd.dwDrawStage == CDDS_ITEMPREPAINT {
                                let selected = draw.nmcd.uItemState.contains(CDIS_SELECTED);
                                let palette = state.theme.get().palette();
                                let root = state.repository.is_some()
                                    && draw.nmcd.dwItemSpec as isize
                                        == SendMessageW(
                                            state.tree,
                                            windows::Win32::UI::Controls::TVM_GETNEXTITEM,
                                            Some(WPARAM(
                                                windows::Win32::UI::Controls::TVGN_ROOT as usize,
                                            )),
                                            None,
                                        )
                                        .0;
                                let reviewed = draw.nmcd.lItemlParam.0 >= 0
                                    && state.file_is_reviewed(draw.nmcd.lItemlParam.0 as usize);
                                draw.clrText = if !selected && !root && draw.nmcd.lItemlParam.0 < 0
                                {
                                    palette.muted
                                } else {
                                    palette.foreground
                                };
                                draw.clrTextBk = match (reviewed, selected) {
                                    (true, true) => palette.reviewed_selected,
                                    (true, false) => palette.reviewed_bg,
                                    (false, true) => palette.selected,
                                    (false, false) => palette.surface,
                                };
                                if draw.nmcd.lItemlParam.0 >= 0 {
                                    return LRESULT(
                                        (CDRF_DODEFAULT | CDRF_NOTIFYPOSTPAINT) as isize,
                                    );
                                }
                                return LRESULT(CDRF_DODEFAULT as isize);
                            }
                            if draw.nmcd.dwDrawStage == CDDS_ITEMPOSTPAINT
                                && draw.nmcd.lItemlParam.0 >= 0
                            {
                                let index = draw.nmcd.lItemlParam.0 as usize;
                                let file = state.files.borrow().get(index).cloned();
                                let reviewed = state.file_is_reviewed(index);
                                if let Some(file) = file {
                                    let status_font = state
                                        .chrome
                                        .mono_font
                                        .borrow()
                                        .as_ref()
                                        .map(|font| font.0)
                                        .or_else(|| {
                                            state.control_font.borrow().as_ref().map(|font| font.0)
                                        })
                                        .unwrap_or_default();
                                    let open_comments = state
                                        .review
                                        .file_open_counts
                                        .borrow()
                                        .get(&file.path)
                                        .copied()
                                        .unwrap_or(0);
                                    if let Err(error) = shell::draw_tree_file(
                                        draw,
                                        &file,
                                        reviewed,
                                        open_comments,
                                        status_font,
                                        state.theme.get(),
                                    ) {
                                        *state.error.borrow_mut() = Some(error.to_string());
                                        PostQuitMessage(1);
                                        return LRESULT(0);
                                    }
                                }
                                return LRESULT(CDRF_DODEFAULT as isize);
                            }
                        }
                    }
                }
                if message == RANGE_SCROLL_MESSAGE && hwnd == state.pane {
                    return match state.set_scroll(wparam.0 as i32) {
                        Ok(()) => LRESULT(0),
                        Err(error) => {
                            *state.error.borrow_mut() = Some(error.to_string());
                            PostQuitMessage(1);
                            LRESULT(error.code().0 as isize)
                        }
                    };
                }
                let result = match message {
                    WM_PAINT if hwnd == state.pane => state
                        .paint()
                        .and_then(|()| state.complete_pending_navigation()),
                    WM_SIZE if hwnd == state.pane => {
                        let _ = InvalidateRect(Some(state.pane), None, false);
                        Ok(())
                    }
                    WM_SIZE if hwnd != state.pane => {
                        state.record_normal_rect();
                        state.resize(hwnd)
                    }
                    WM_MOVE | WM_EXITSIZEMOVE if hwnd == state.frame => {
                        state.record_normal_rect();
                        Ok(())
                    }
                    WM_ACTIVATE if hwnd == state.frame => {
                        if (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
                            state.focus_before_deactivation.set(GetFocus());
                        }
                        return DefWindowProcW(hwnd, message, wparam, lparam);
                    }
                    // Windows gives the focus to the frame on activation, but the frame handles no
                    // keys. Without this, the keyboard does nothing until the user clicks.
                    WM_SETFOCUS if hwnd == state.frame => {
                        let previous = state.focus_before_deactivation.get();
                        let usable = IsChild(state.frame, previous).as_bool()
                            && IsWindowVisible(previous).as_bool()
                            && windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(
                                previous,
                            )
                            .as_bool();
                        let _ = SetFocus(Some(if usable { previous } else { state.pane }));
                        Ok(())
                    }
                    WM_VSCROLL if hwnd == state.pane => state.scroll_command(wparam.0 as u16),
                    WM_MOUSEWHEEL => state.wheel((wparam.0 >> 16) as u16 as i16 as i32),
                    WM_LBUTTONDOWN if hwnd == state.pane => {
                        // A null previous focus is valid. Verify the new focus, not the old HWND.
                        let previous = SetFocus(Some(state.pane));
                        if GetFocus() == state.pane {
                            state.pointer(message, wparam, lparam)
                        } else {
                            Err(previous.err().unwrap_or_else(|| {
                                windows::core::Error::new(
                                    windows::core::HRESULT(0x80004005u32 as i32),
                                    "native pane did not receive keyboard focus",
                                )
                            }))
                        }
                    }
                    WM_MOUSEMOVE | WM_LBUTTONUP if hwnd == state.pane => {
                        state.pointer(message, wparam, lparam)
                    }
                    m if m == windows::Win32::UI::Controls::WM_MOUSELEAVE && hwnd == state.pane => {
                        if state.review.hovered_gutter.replace(None).is_some() {
                            let _ = InvalidateRect(Some(state.pane), None, false);
                        }
                        state.update_pane_tooltip(None);
                        Ok(())
                    }
                    WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP if hwnd == state.frame => {
                        state.sidebar_pointer(message, lparam)
                    }
                    WM_CAPTURECHANGED if hwnd == state.frame => {
                        state.dragging_sidebar.set(None);
                        Ok(())
                    }
                    WM_CAPTURECHANGED if hwnd == state.pane => {
                        state.anchor.set(None);
                        Ok(())
                    }
                    WM_COPY if hwnd == state.pane => state.copy_selection(),
                    WM_CONTEXTMENU if hwnd == state.pane => state.context_menu(lparam),
                    WM_CONTEXTMENU if hwnd == state.tree => state.tree_context_menu(lparam),
                    m if m == crate::picker::PICKER_SELECT_MESSAGE && hwnd == state.frame => {
                        state.select_source_index(wparam.0)
                    }
                    m if m == crate::dialogs::BLAME_COPY_MESSAGE && hwnd == state.frame => {
                        let raw = state
                            .blame_popup
                            .borrow()
                            .as_ref()
                            .map(crate::dialogs::BlameDialogPopup::raw_text)
                            .unwrap_or_default();
                        if !raw.is_empty() {
                            put_clipboard(state.frame, &raw).and_then(|()| {
                                state.set_action_status("Copied blame output to clipboard.")
                            })
                        } else {
                            Ok(())
                        }
                    }
                    m if m == INLINE_EDIT_SUBMIT_MSG && hwnd == state.frame => {
                        state.submit_inline_composer()
                    }
                    m if m == INLINE_EDIT_CANCEL_MSG && hwnd == state.frame => {
                        state.close_inline_composer()
                    }
                    WM_CHAR if hwnd == state.pane && wparam.0 == 3 => state.copy_selection(),
                    WM_CHAR if hwnd == state.pane && wparam.0 == 1 => state.select_all(),
                    WM_DPICHANGED if hwnd == state.frame => {
                        // SAFETY: WM_DPICHANGED supplies a RECT that remains valid during this synchronous callback.
                        let suggested = &*(lparam.0 as *const RECT);
                        let dpi_x = (wparam.0 & 0xffff) as u32;
                        let dpi_y = ((wparam.0 >> 16) & 0xffff) as u32;
                        if dpi_x == 0 || dpi_y == 0 {
                            Err(windows::core::Error::new(
                                windows::core::HRESULT(0x80070057u32 as i32),
                                "native DPI change supplied a zero scale",
                            ))
                        } else {
                            state.dpi_x.set(dpi_x);
                            state.dpi_y.set(dpi_y);
                            let cleanup = state
                                .control_font
                                .borrow()
                                .as_ref()
                                .map(|font| font.1.clone())
                                .ok_or_else(unavailable);
                            if let Err(error) =
                                cleanup.and_then(|cleanup| state.update_control_font(cleanup))
                            {
                                *state.error.borrow_mut() = Some(error.to_string());
                                PostQuitMessage(1);
                                return LRESULT(0);
                            }
                            SetWindowPos(
                                hwnd,
                                None,
                                suggested.left,
                                suggested.top,
                                suggested.right - suggested.left,
                                suggested.bottom - suggested.top,
                                SWP_NOZORDER | SWP_NOACTIVATE,
                            )
                            .and_then(|()| state.resize(hwnd))
                            .and_then(|()| InvalidateRect(Some(state.pane), None, false).ok())
                        }
                    }
                    WM_KEYDOWN if hwnd == state.pane => {
                        if wparam.0 as u16
                            == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0
                            && state.find.borrow().open
                        {
                            return match state.close_find_bar() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if matches!(wparam.0 as u16, 0x09 | 0x0d | 0x20) {
                            return match state.fold_key(wparam.0 as u16) {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x41 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                            return match state.select_all() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x43 && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                            return match state.copy_selection() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        if wparam.0 == 0x43
                            && GetKeyState(VK_CONTROL.0 as i32) >= 0
                            && GetKeyState(
                                windows::Win32::UI::Input::KeyboardAndMouse::VK_MENU.0 as i32,
                            ) >= 0
                        {
                            return match state.open_inline_composer_for_selection() {
                                Ok(()) => LRESULT(0),
                                Err(error) => {
                                    *state.error.borrow_mut() = Some(error.to_string());
                                    PostQuitMessage(1);
                                    LRESULT(0)
                                }
                            };
                        }
                        let command = match VIRTUAL_KEY(wparam.0 as u16) {
                            VK_UP => SB_LINEUP,
                            VK_DOWN => SB_LINEDOWN,
                            VK_PRIOR => SB_PAGEUP,
                            VK_NEXT => SB_PAGEDOWN,
                            VK_HOME => SB_TOP,
                            VK_END => SB_BOTTOM,
                            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
                        };
                        state.scroll_command(command.0 as u16)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::HELP => {
                        let result = MessageBoxW(Some(state.frame),
                            w!("Ctrl+F  Find in file\nF3 / Shift+F3  Find next / previous match\nCtrl+P  Find file\nCtrl+C  Copy source\nCtrl+A  Select all source\nCtrl+\\  Unified / Split\nF7 / Shift+F7  Next / previous change\nAlt+Down / Alt+Up  Next / previous file\nAlt+Right / Alt+Left  Next / previous history source\nF5  Refresh\nCtrl+Shift+L  Light / dark theme\nCtrl+Shift+R  Reset window position\nEnter  Expand focused context\nEsc  Cancel / close find"),
                            w!("sd vdiff - Keyboard shortcuts"), MB_OK | MB_ICONINFORMATION);
                        if result.0 == 0 {
                            Err(windows::core::Error::from_thread())
                        } else {
                            Ok(())
                        }
                    }
                    WM_COMMAND if !state.source_command_enabled(wparam.0 & 0xffff) => Ok(()),
                    WM_COMMAND if wparam.0 & 0xffff == SPLIT_COMMAND => {
                        state.split.set(!state.split.get());
                        state.replace_presentation()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::MORE_NAVIGATION => {
                        use windows::Win32::Foundation::{
                            GetLastError, SetLastError, POINT, WIN32_ERROR,
                        };
                        use windows::Win32::Graphics::Gdi::ClientToScreen;
                        use windows::Win32::UI::Controls::TB_GETRECT;
                        (|| {
                            let mut rect = RECT::default();
                            if SendMessageW(
                                state.toolbar,
                                TB_GETRECT,
                                Some(WPARAM(shell::MORE_NAVIGATION)),
                                Some(LPARAM(&mut rect as *mut _ as isize)),
                            )
                            .0 == 0
                            {
                                Err(invalid_text(
                                    "native navigation overflow position unavailable",
                                ))
                            } else {
                                let mut position = POINT {
                                    x: rect.left,
                                    y: rect.bottom,
                                };
                                ClientToScreen(state.toolbar, &mut position).ok()?;
                                let menu = GetSubMenu(GetMenu(state.frame), 3);
                                SetLastError(WIN32_ERROR(0));
                                let command = TrackPopupMenu(
                                    menu,
                                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                                    position.x,
                                    position.y,
                                    None,
                                    state.frame,
                                    None,
                                )
                                .0;
                                if command == 0 && GetLastError().0 != 0 {
                                    return Err(windows::core::Error::from_thread());
                                }
                                if command != 0 {
                                    SendMessageW(
                                        state.frame,
                                        WM_COMMAND,
                                        Some(WPARAM(command as usize)),
                                        None,
                                    );
                                }
                                Ok(())
                            }
                        })()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::THEME => {
                        state.theme.set(if state.theme.get() == shell::Theme::Dark {
                            shell::Theme::Light
                        } else {
                            shell::Theme::Dark
                        });
                        state.apply_theme()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::RESET_POSITION => {
                        state.reset_window_position()
                    }
                    WM_COMMAND
                        if matches!(
                            wparam.0 & 0xffff,
                            shell::PREVIOUS_SOURCE | shell::NEXT_SOURCE
                        ) =>
                    {
                        state.navigate_source(wparam.0 & 0xffff == shell::NEXT_SOURCE)
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::CHANGES | shell::ALL) => {
                        state.all_lines.set(wparam.0 & 0xffff == shell::ALL);
                        {
                            state.scroll_y.set(0);
                        }
                        state
                            .replace_presentation()
                            .and_then(|()| state.rebuild_file_tree())
                    }
                    WM_COMMAND if matches!(wparam.0 & 0xffff, shell::UNIFIED | shell::SPLIT) => {
                        state.split.set(wparam.0 & 0xffff == shell::SPLIT);
                        state.replace_presentation()
                    }
                    WM_COMMAND
                        if matches!(wparam.0 & 0xffff, shell::FIND | shell::SEARCH_FIELD) =>
                    {
                        let _ = SetFocus(Some(state.chrome.search));
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_IN_FILE => state.open_find_bar(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_FIELD => {
                        if !state.chrome.find_input.is_invalid() {
                            let _ = SetFocus(Some(state.chrome.find_input));
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_CLOSE => state.close_find_bar(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_CASE => state.toggle_find_case(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_NEXT => {
                        state.navigate_find(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::FIND_PREVIOUS => {
                        state.navigate_find(false)
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::FIND_INPUT
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        state.on_find_query_changed()
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::FIND_INPUT
                            && matches!((wparam.0 >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) =>
                    {
                        if !state.chrome.find_field.is_invalid() {
                            let _ = InvalidateRect(Some(state.chrome.find_field), None, false);
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::IGNORE_WHITESPACE => {
                        state.toggle_ignore_whitespace()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::CLEAR_SEARCH => {
                        SetWindowTextW(state.chrome.search, w!("")).map(|()| {
                            let _ = SetFocus(Some(state.chrome.search));
                        })
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::SHOW_WHITESPACE => {
                        state.show_whitespace.set(!state.show_whitespace.get());
                        InvalidateRect(Some(state.pane), None, false)
                            .ok()
                            .and_then(|()| state.rebuild_file_tree())
                            .and_then(|()| state.publish_command_state())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == shell::REVIEWED => state.toggle_reviewed(),
                    WM_COMMAND if wparam.0 & 0xffff == shell::REFRESH => {
                        state.start_refresh_spinner().and_then(|()| {
                            let result = state.publish_command_state().and_then(|()| {
                                if let Some(runtime) = state.live.as_ref() {
                                    runtime
                                        .commands
                                        .send(SourceLiveCommand::Refresh)
                                        .map_err(|e| invalid_text(e.to_string()))
                                } else {
                                    Ok(())
                                }
                            });
                            if result.is_err() {
                                let _ = state.stop_refresh_spinner();
                            }
                            result
                        })
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == shell::SEARCH
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        state
                            .layout_search_actions()
                            .and_then(|()| state.rebuild_file_tree())
                            .and_then(|()| state.publish_command_state())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == PREVIOUS_FILE_COMMAND => {
                        state.navigate_file(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == NEXT_FILE_COMMAND => {
                        state.navigate_file(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == PREVIOUS_CHANGE_COMMAND => {
                        state.navigate_change(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == NEXT_CHANGE_COMMAND => {
                        state.navigate_change(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == COPY_COMMAND => state.copy_selection(),
                    WM_COMMAND if wparam.0 & 0xffff == SELECT_ALL_COMMAND => state.select_all(),
                    WM_COMMAND if wparam.0 & 0xffff == ADD_COMMENT_COMMAND => {
                        state.open_inline_composer_for_selection()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_CHUNK_COMMAND => {
                        state.revert_chunk_at_context_row()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_OLD_COMMAND => state
                        .open_blame_drawer(soda_ui_contract::NativeContextAction::Blame {
                            old: true,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == BLAME_NEW_COMMAND => state
                        .open_blame_drawer(soda_ui_contract::NativeContextAction::Blame {
                            old: false,
                        }),
                    WM_COMMAND if wparam.0 & 0xffff == COPY_ALL_NOTES_COMMAND => {
                        state.send_review(soda_ui_contract::NativeContextAction::CopyAllNotes)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CLOSE_REVIEW_COMMAND => {
                        state.close_blame_drawer()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == HISTORY_SOURCE_CONTROL => {
                        state.open_source_picker()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ASSIGN_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::Assign)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::Revert)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ASSIGN_LINE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::AssignLine)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == REVERT_CL_COMMAND => {
                        state.open_file_action(NativeActionPrompt::RevertChangelist)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == SUBMIT_CL_COMMAND => {
                        state.open_file_action(NativeActionPrompt::SubmitChangelist)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == RESOLVE_FILE_COMMAND => {
                        state.open_file_action(NativeActionPrompt::ResolveFile)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == RESOLVE_CHUNK_COMMAND => {
                        state.open_file_action(NativeActionPrompt::ResolveChunk)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CONTINUE_MERGE_COMMAND => {
                        state.run_merge_transaction_command(true)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == ABORT_MERGE_COMMAND => {
                        state.run_merge_transaction_command(false)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_OURS_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Ours)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_THEIRS_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Theirs)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BASE_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::Base)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BOTH_OURS_FIRST_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::BothOursFirst)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == STAGE_BOTH_THEIRS_FIRST_COMMAND => {
                        state.stage_merge_pick(soda_ui_contract::NativeStagedPick::BothTheirsFirst)
                    }
                    WM_COMMAND if wparam.0 & 0xffff == EDIT_RESULT_COMMAND => {
                        state.toggle_manual_merge_edit()
                    }
                    WM_COMMAND
                        if wparam.0 & 0xffff == MERGE_PREVIEW_CONTROL
                            && (wparam.0 >> 16) as u32 == EN_CHANGE =>
                    {
                        if !state.suppress_merge_preview_change.get() {
                            if let Some(draft) = state.conflict_draft.borrow_mut().as_mut() {
                                draft.mark_editor_modified();
                            }
                            state.sync_stage_button_state();
                        }
                        Ok(())
                    }
                    WM_COMMAND if wparam.0 & 0xffff == UNDO_STAGED_COMMAND => {
                        state.undo_merge_draft()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == DISCARD_STAGED_COMMAND => {
                        state.discard_merge_draft()
                    }
                    WM_COMMAND
                        if matches!(
                            wparam.0 & 0xffff,
                            MERGE_REFERENCE_CONTROL | MERGE_CHUNK_CONTROL
                        ) && (wparam.0 >> 16) as u32 == CBN_SELCHANGE =>
                    {
                        state.update_merge_preview()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == APPLY_ACTION_COMMAND => {
                        state.apply_file_action()
                    }
                    WM_COMMAND if wparam.0 & 0xffff == CANCEL_ACTION_COMMAND => {
                        state.close_action_input().map(|_| ())
                    }
                    WM_NOTIFY => {
                        let header = &*(lparam.0 as *const NMHDR);
                        if header.hwndFrom == state.tree
                            && header.code == windows::Win32::UI::Controls::NM_RCLICK
                        {
                            let pos = GetMessagePos();
                            state.tree_context_menu(LPARAM(pos as isize))
                        } else if (header.hwndFrom == state.toolbar
                            && header.code == windows::Win32::UI::Controls::TBN_GETINFOTIPW)
                            || (header.code == windows::Win32::UI::Controls::TTN_GETDISPINFOW
                                && state
                                    .control_tooltips
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|tips| header.hwndFrom == tips.window.0))
                        {
                            state.describe_tooltip(lparam)
                        } else if header.hwndFrom == state.tree && header.code == TVN_SELCHANGEDW {
                            let notification = &*(lparam.0 as *const NMTREEVIEWW);
                            if notification.itemNew.lParam.0 < 0 {
                                return LRESULT(0);
                            }
                            let index = notification.itemNew.lParam.0 as usize;
                            let applying = state.applying_adopt.get();
                            let (active, incoming) = {
                                let identities = state.live_identities.borrow();
                                (
                                    live_identity_label(state.live_active.borrow().as_ref()),
                                    live_identity_at(&identities, index),
                                )
                            };
                            let same = state.live_same_presented_file(state.selected.get(), index);
                            let decision = if applying {
                                "suppressed"
                            } else if same {
                                "same"
                            } else {
                                "select"
                            };
                            let detail = format!(
                                " active={active} incoming={incoming} index={index} applying_adopt={applying} decision={decision}"
                            );
                            if let Err(error) = emit_live_observe(
                                &state.diagnostic,
                                LiveObserve {
                                    stage: "tvn-select",
                                    hwnd: state.pane,
                                    command_id: None,
                                    generation: state.live_generation.get(),
                                    presentation: state.presentation.get(),
                                    document_chars: 0,
                                    split: state.split.get(),
                                    scroll_y: state.scroll_y.get(),
                                    range: None,
                                    dest_start: None,
                                    detail: Some(&detail),
                                },
                            ) {
                                Err(error)
                            } else if applying {
                                Ok(())
                            } else if same {
                                state.selected.set(index);
                                Ok(())
                            } else if !state.confirm_discard_dirty_conflict_draft("Switch file") {
                                let current = state.selected.get();
                                if let Some(item) = state
                                    .tree_items
                                    .borrow()
                                    .get(current)
                                    .copied()
                                    .filter(|item| item.0 != 0)
                                {
                                    use windows::Win32::UI::Controls::{
                                        TVGN_CARET, TVM_SELECTITEM,
                                    };
                                    let prev_applying = state.applying_adopt.replace(true);
                                    SendMessageW(
                                        state.tree,
                                        TVM_SELECTITEM,
                                        Some(WPARAM(TVGN_CARET as usize)),
                                        Some(LPARAM(item.0)),
                                    );
                                    state.applying_adopt.set(prev_applying);
                                }
                                Ok(())
                            } else {
                                state.selected.set(index);
                                state.scroll_y.set(0);
                                state.request_live_select(index)
                            }
                        } else {
                            Ok(())
                        }
                    }
                    WM_CLOSE if hwnd != state.pane => {
                        if state.has_dirty_conflict_draft()
                            && !state.confirm_discard_dirty_conflict_draft("Close viewer")
                        {
                            return LRESULT(0);
                        }
                        if let Some(placement) =
                            capture_window_placement(state.frame, state.last_normal_rect.get())
                        {
                            state.persist_placement(placement);
                        }
                        if let Some(popup) = state.action_popup.borrow_mut().take() {
                            popup.destroy();
                        }
                        if let Some(popup) = state.blame_popup.borrow_mut().take() {
                            popup.destroy();
                        }
                        state.layouts.replace(Rc::default());
                        state.target.borrow_mut().take();
                        DestroyWindow(hwnd)
                    }
                    WM_DESTROY if hwnd != state.pane => {
                        PostQuitMessage(0);
                        Ok(())
                    }
                    _ => return DefWindowProcW(hwnd, message, wparam, lparam),
                };
                if let Err(error) = result {
                    *state.error.borrow_mut() =
                        Some(format!("native message {message:#x} on {hwnd:?}: {error}"));
                    PostQuitMessage(1);
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => {
            // SAFETY: Callback runs on the viewer UI thread; quit cleanly on panic.
            unsafe {
                PostQuitMessage(1);
            }
            LRESULT(0)
        }
    }
}

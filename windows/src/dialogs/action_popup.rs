use super::action_state::*;
use super::*;

impl ActionPopupState {
    pub(super) fn paint(&self, hdc: HDC) {
        let mut rect = RECT::default();
        // SAFETY: Double-buffered GDI paint on owned popup window with RAII cleanup.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            if let Some(buffer) = DoubleBuffer::new(hdc, w, h) {
                self.paint_into(buffer.dc(), &rect);
                buffer.blit();
            } else {
                self.paint_into(hdc, &rect);
            }
        }
    }

    pub(super) fn paint_dropdown(&self, hdc: HDC, dd: HWND) {
        let mut rect = RECT::default();
        // SAFETY: Double-buffered GDI paint on owned dropdown popup window with RAII cleanup.
        unsafe {
            let _ = GetClientRect(dd, &mut rect);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            if let Some(buffer) = DoubleBuffer::new(hdc, w, h) {
                self.paint_dropdown_into(buffer.dc(), &rect);
                buffer.blit();
            } else {
                self.paint_dropdown_into(hdc, &rect);
            }
        }
    }

    pub(super) fn paint_dropdown_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let scale = self.scale();
        let entries = self.dropdown_entries();
        let row_h = self.px(28.0).max(22);
        let pad_y = self.px(4.0);
        let visible_rows = ((rect.bottom - rect.top - pad_y * 2) / row_h).max(1) as usize;
        let max_scroll = entries.len().saturating_sub(visible_rows) as i32;
        let scroll = self.dropdown_scroll.get().clamp(0, max_scroll);
        self.dropdown_scroll.set(scroll);
        let has_scrollbar = entries.len() > visible_rows;
        let content_right = if has_scrollbar {
            rect.right - self.px(10.0)
        } else {
            rect.right - self.px(4.0)
        };
        let hot = self.dropdown_hot.get();

        // SAFETY: Valid memory HDC and popup fonts owned by this thread.
        unsafe {
            let bg = CreateSolidBrush(palette.header);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());
            SetBkMode(hdc, TRANSPARENT);

            for (slot, entry) in entries
                .iter()
                .skip(scroll as usize)
                .take(visible_rows)
                .enumerate()
            {
                let idx = scroll as usize + slot;
                let ry = pad_y + (slot as i32) * row_h;
                let row_rect = RECT {
                    left: self.px(4.0),
                    top: ry,
                    right: content_right,
                    bottom: ry + row_h,
                };
                if hot == Some(idx) {
                    draw_rounded_box(
                        hdc,
                        &row_rect,
                        self.px(5.0),
                        palette.selected,
                        palette.selected,
                    );
                }
                let mut text_right = row_rect.right - self.px(8.0);
                if entry.is_current_cl {
                    let prev = SelectObject(hdc, self.label_font.get().into());
                    let tag = "current";
                    let mut calc = RECT {
                        left: 0,
                        top: 0,
                        right: self.px(80.0),
                        bottom: self.px(18.0),
                    };
                    let _ = draw_text_str(
                        hdc,
                        tag,
                        &mut calc,
                        windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE,
                    );
                    SelectObject(hdc, prev);
                    let pill_w = (calc.right - calc.left) + self.px(14.0);
                    let pill_x = row_rect.right - self.px(6.0) - pill_w;
                    let _ = draw_pill(
                        hdc,
                        self.label_font.get(),
                        pill_x,
                        ry + row_h / 2,
                        tag,
                        (palette.raised, palette.muted),
                        scale,
                    );
                    text_right = pill_x - self.px(6.0);
                } else if entry.is_exact_input && !entry.is_create {
                    let check_box = RECT {
                        left: row_rect.right - self.px(22.0),
                        top: ry + (row_h - self.px(14.0)) / 2,
                        right: row_rect.right - self.px(8.0),
                        bottom: ry + (row_h + self.px(14.0)) / 2,
                    };
                    draw_checkmark(hdc, &check_box, palette.accent, scale);
                    text_right = check_box.left - self.px(6.0);
                }

                let prev = SelectObject(hdc, self.body_font.get().into());
                let label = if entry.is_create {
                    format!("+ Create changelist \"{}\"", entry.name)
                } else {
                    entry.name.clone()
                };
                SetTextColor(
                    hdc,
                    if entry.is_create {
                        palette.badge_text
                    } else {
                        palette.text
                    },
                );
                let mut tr = RECT {
                    left: row_rect.left + self.px(8.0),
                    top: ry,
                    right: text_right,
                    bottom: ry + row_h,
                };
                let _ = draw_text_str(
                    hdc,
                    &label,
                    &mut tr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, prev);
            }

            if has_scrollbar {
                let track_h = (rect.bottom - rect.top - pad_y * 2).max(20);
                let thumb_h = ((visible_rows as f32 / entries.len() as f32) * track_h as f32)
                    .round()
                    .max(self.px(18.0) as f32) as i32;
                let thumb_y = pad_y
                    + ((scroll as f32 / max_scroll.max(1) as f32) * (track_h - thumb_h) as f32)
                        .round() as i32;
                let thumb = RECT {
                    left: rect.right - self.px(6.0),
                    top: thumb_y,
                    right: rect.right - self.px(2.0),
                    bottom: thumb_y + thumb_h,
                };
                draw_rounded_box(hdc, &thumb, self.px(4.0), palette.border, palette.border);
            }

            // Outer border.
            let border_brush = CreateSolidBrush(palette.accent);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: 1,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - 1,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: rect.right - 1,
                    top: 0,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                border_brush,
            );
            let _ = DeleteObject(border_brush.into());
        }
    }

    pub(super) fn draw_button(&self, dis: &DRAWITEMSTRUCT) {
        let palette = dialog_palette(self.dark.get());
        let is_primary = dis.CtlID == APPLY_ACTION_COMMAND as u32;
        let disabled = !unsafe { IsWindowEnabled(dis.hwndItem).as_bool() };
        let pressed = (dis.itemState.0 & 1) != 0; // ODS_SELECTED
        let focused = (dis.itemState.0 & 16) != 0; // ODS_FOCUS
        let dynamic_label;
        let label = if is_primary {
            if self.kind.get() == ActionDialogKind::Assign {
                let checked = self.checked_file_count();
                dynamic_label = match checked {
                    0 => "Assign".to_owned(),
                    1 => "Assign 1 file".to_owned(),
                    n => format!("Assign {n} files"),
                };
                dynamic_label.as_str()
            } else {
                self.kind.get().primary_label()
            }
        } else {
            "Cancel"
        };
        let (bg, border, fg) = if disabled {
            (palette.disabled_bg, palette.divider, palette.disabled_text)
        } else if is_primary {
            let destructive = self.kind.get().is_destructive();
            let fill = if destructive {
                if pressed {
                    palette.danger_hover
                } else {
                    palette.danger
                }
            } else if pressed {
                palette.accent_hover
            } else {
                palette.accent
            };
            (
                fill,
                if focused { palette.text } else { fill },
                palette.accent_text,
            )
        } else {
            let fill = if pressed {
                palette.button_hover
            } else {
                palette.button_bg
            };
            (
                fill,
                if focused {
                    palette.accent
                } else {
                    palette.border
                },
                palette.text,
            )
        };
        // SAFETY: Valid DRAWITEMSTRUCT HDC and RECT provided by WM_DRAWITEM.
        unsafe {
            let bg_brush = CreateSolidBrush(palette.surface);
            FillRect(dis.hDC, &dis.rcItem, bg_brush);
            let _ = DeleteObject(bg_brush.into());
            draw_rounded_box(dis.hDC, &dis.rcItem, self.px(6.0), bg, border);
            SetBkMode(dis.hDC, TRANSPARENT);
            let prev_font = SelectObject(dis.hDC, self.body_font.get().into());
            SetTextColor(dis.hDC, fg);
            let mut tr = dis.rcItem;
            let _ = draw_text_str(
                dis.hDC,
                label,
                &mut tr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            SelectObject(dis.hDC, prev_font);
        }
    }

    pub(super) fn forward_command(&self, command: usize) {
        if command == APPLY_ACTION_COMMAND
            && !self.apply.is_invalid()
            && !unsafe { IsWindowEnabled(self.apply).as_bool() }
        {
            return;
        }
        self.close_dropdown();
        // SAFETY: Valid owner frame HWND on this UI thread.
        unsafe {
            SendMessageW(self.owner, WM_COMMAND, Some(WPARAM(command)), None);
        }
    }
}

unsafe extern "system" fn cl_dropdown_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ActionPopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                state.paint_dropdown(hdc, hwnd);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !state.dropdown_tracking_mouse.get() {
                state.dropdown_tracking_mouse.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let pad_y = state.px(4.0);
            let row_h = state.px(28.0).max(22);
            let entries_len = state.dropdown_entries().len();
            let new_hot = if y >= pad_y {
                let idx = state.dropdown_scroll.get() as usize + ((y - pad_y) / row_h) as usize;
                (idx < entries_len).then_some(idx)
            } else {
                None
            };
            if state.dropdown_hot.replace(new_hot) != new_hot {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.dropdown_tracking_mouse.set(false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let pad_y = state.px(4.0);
            let row_h = state.px(28.0).max(22);
            if y >= pad_y {
                let idx = state.dropdown_scroll.get() as usize + ((y - pad_y) / row_h) as usize;
                if idx < state.dropdown_entries().len() {
                    state.pick_dropdown_entry(idx);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
            let step = if delta > 0 { -1 } else { 1 };
            let max_scroll = state.dropdown_entries().len().saturating_sub(6) as i32;
            state
                .dropdown_scroll
                .set((state.dropdown_scroll.get() + step).clamp(0, max_scroll));
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn action_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const ActionPopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let is_cl_input = hwnd == state.input;
        let prev = if is_cl_input {
            state.prev_input_proc.get()
        } else {
            state.prev_line_proc.get()
        };
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_DOWN.0 && is_cl_input {
                    if !state.dropdown_open.get() {
                        state.open_dropdown(false);
                    } else {
                        state.move_dropdown_selection(1);
                    }
                    return LRESULT(0);
                }
                if vk == VK_UP.0 && is_cl_input && state.dropdown_open.get() {
                    state.move_dropdown_selection(-1);
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 {
                    if state.dropdown_open.get() {
                        state.close_dropdown();
                    } else {
                        state.forward_command(CANCEL_ACTION_COMMAND);
                    }
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 {
                    if is_cl_input && state.dropdown_open.get() {
                        if let Some(hot) = state.dropdown_hot.get() {
                            state.pick_dropdown_entry(hot);
                        } else {
                            state.close_dropdown();
                        }
                        return LRESULT(0);
                    }
                    state.forward_command(APPLY_ACTION_COMMAND);
                    return LRESULT(0);
                }
                if vk == VK_TAB.0 && state.kind.get() == ActionDialogKind::AssignLine {
                    state.close_dropdown();
                    let target = if is_cl_input { state.line } else { state.input };
                    unsafe {
                        let _ = SetFocus(Some(target));
                        SendMessageW(target, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                        let _ = InvalidateRect(Some(state.hwnd), None, false);
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                let ch = wparam.0 as u32;
                if ch == 13 || ch == 27 || ch == 9 {
                    return LRESULT(0);
                }
            }
            windows::Win32::UI::WindowsAndMessaging::WM_SETFOCUS => unsafe {
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            },
            windows::Win32::UI::WindowsAndMessaging::WM_KILLFOCUS => {
                if is_cl_input {
                    state.close_dropdown();
                }
                unsafe {
                    let _ = InvalidateRect(Some(state.hwnd), None, false);
                }
            }
            _ => {}
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn action_button_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const ActionPopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = if hwnd == state.apply {
            state.prev_apply_proc.get()
        } else {
            state.prev_cancel_proc.get()
        };
        if msg == WM_KEYDOWN && (wparam.0 as u16) == VK_ESCAPE.0 {
            if state.dropdown_open.get() {
                state.close_dropdown();
            } else {
                state.forward_command(CANCEL_ACTION_COMMAND);
            }
            return LRESULT(0);
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn action_dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        let slot = cs.lpCreateParams as *mut Option<Box<ActionPopupState>>;
        if !slot.is_null() {
            unsafe {
                if let Some(mut state) = (*slot).take() {
                    state.hwnd = hwnd;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
                }
            }
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut ActionPopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_CREATE => {
            unsafe {
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let hinst: HINSTANCE = instance.into();
                let dd_wc = WNDCLASSW {
                    style: CS_DROPSHADOW,
                    lpfnWndProc: Some(cl_dropdown_wnd_proc),
                    hInstance: hinst,
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    lpszClassName: CL_DROPDOWN_CLASS,
                    ..Default::default()
                };
                let _ = RegisterClassW(&dd_wc);
                let dd_hwnd = CreateWindowExW(
                    Default::default(),
                    CL_DROPDOWN_CLASS,
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    240,
                    120,
                    Some(hwnd),
                    None,
                    Some(hinst),
                    Some(ptr as *const c_void),
                )
                .unwrap_or_default();
                state.dropdown_hwnd.set(dd_hwnd);

                let input = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            ES_AUTOHSCROLL as u32,
                        ),
                    0,
                    0,
                    100,
                    24,
                    Some(hwnd),
                    Some(HMENU(ACTION_INPUT_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let line = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            ES_AUTOHSCROLL as u32,
                        ),
                    0,
                    0,
                    100,
                    24,
                    Some(hwnd),
                    Some(HMENU(ACTION_LINE_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let apply = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Apply action"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    100,
                    30,
                    Some(hwnd),
                    Some(HMENU(APPLY_ACTION_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let cancel = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Cancel action"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    80,
                    30,
                    Some(hwnd),
                    Some(HMENU(CANCEL_ACTION_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                (*ptr).input = input;
                (*ptr).line = line;
                (*ptr).apply = apply;
                (*ptr).cancel = cancel;
                if !input.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        input,
                        GWLP_WNDPROC,
                        action_edit_subclass_proc as *const () as isize,
                    );
                    state.prev_input_proc.set(prev);
                }
                if !line.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        line,
                        GWLP_WNDPROC,
                        action_edit_subclass_proc as *const () as isize,
                    );
                    state.prev_line_proc.set(prev);
                }
                if !apply.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        apply,
                        GWLP_WNDPROC,
                        action_button_subclass_proc as *const () as isize,
                    );
                    state.prev_apply_proc.set(prev);
                }
                if !cancel.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        cancel,
                        GWLP_WNDPROC,
                        action_button_subclass_proc as *const () as isize,
                    );
                    state.prev_cancel_proc.set(prev);
                }
                state.recreate_resources();
                apply_dwm_popup_chrome(hwnd, state.dark.get());
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                state.paint(hdc);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            state.layout();
            LRESULT(0)
        }
        WM_MOVE => {
            state.close_dropdown();
            LRESULT(0)
        }
        WM_DRAWITEM => {
            let dis = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
            state.draw_button(dis);
            LRESULT(1)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut c_void);
            let palette = dialog_palette(state.dark.get());
            unsafe {
                SetTextColor(hdc, palette.text);
                SetBkColor(hdc, palette.raised);
            }
            LRESULT(state.edit_brush.get().0 as isize)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if code == 0 && (id == APPLY_ACTION_COMMAND || id == CANCEL_ACTION_COMMAND) {
                state.forward_command(id);
                return LRESULT(0);
            }
            if id == ACTION_INPUT_CONTROL && code == EN_CHANGE && !state.suppress_en_change.get() {
                state.refresh_dropdown_after_edit();
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                if state.dropdown_open.get() {
                    state.close_dropdown();
                } else {
                    state.forward_command(CANCEL_ACTION_COMMAND);
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                state.forward_command(APPLY_ACTION_COMMAND);
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let pt_screen = POINT {
                x: (lparam.0 & 0xFFFF) as i16 as i32,
                y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
            };
            let mut wr = RECT::default();
            unsafe {
                let _ = GetWindowRect(hwnd, &mut wr);
            }
            let x = pt_screen.x - wr.left;
            let y = pt_screen.y - wr.top;
            if y < state.px(50.0) && !pt_in_rect(&state.close_rect.get(), x, y) {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !state.tracking_mouse.get() {
                state.tracking_mouse.set(true);
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            let new_close_hot = pt_in_rect(&state.close_rect.get(), x, y);
            let new_dd_hot = matches!(
                state.kind.get(),
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) && pt_in_rect(&state.dropdown_btn_rect.get(), x, y);
            let is_assign = state.kind.get() == ActionDialogKind::Assign;
            let new_all_hot = is_assign && pt_in_rect(&state.select_all_rect.get(), x, y);
            let new_none_hot = is_assign && pt_in_rect(&state.select_none_rect.get(), x, y);
            let new_file_hot = if is_assign {
                let list_rect = state.file_list_rect.get();
                if pt_in_rect(&list_rect, x, y) {
                    let row_h = state.px(28.0).max(22);
                    let rel_y = y - (list_rect.top + state.px(4.0));
                    if rel_y >= 0 {
                        let slot = (rel_y / row_h) as usize;
                        let visible_rows = ((list_rect.bottom - list_rect.top - state.px(8.0))
                            / row_h)
                            .max(1) as usize;
                        let idx = state.file_scroll.get() as usize + slot;
                        (slot < visible_rows && idx < state.assignable_files.borrow().len())
                            .then_some(slot)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if state.close_hot.replace(new_close_hot) != new_close_hot
                || state.dropdown_btn_hot.replace(new_dd_hot) != new_dd_hot
                || state.select_all_hot.replace(new_all_hot) != new_all_hot
                || state.select_none_hot.replace(new_none_hot) != new_none_hot
                || state.hovered_file_row.replace(new_file_hot) != new_file_hot
            {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            let changed = state.close_hot.replace(false)
                || state.dropdown_btn_hot.replace(false)
                || state.select_all_hot.replace(false)
                || state.select_none_hot.replace(false)
                || state.hovered_file_row.replace(None).is_some();
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if pt_in_rect(&state.close_rect.get(), x, y) {
                state.forward_command(CANCEL_ACTION_COMMAND);
                return LRESULT(0);
            }
            if matches!(
                state.kind.get(),
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) && pt_in_rect(&state.dropdown_btn_rect.get(), x, y)
            {
                if state.dropdown_open.get() {
                    state.close_dropdown();
                } else {
                    unsafe {
                        let _ = SetFocus(Some(state.input));
                    }
                    state.open_dropdown(false);
                }
                return LRESULT(0);
            }
            if state.dropdown_open.get() {
                state.close_dropdown();
            }
            if state.kind.get() == ActionDialogKind::Assign && !state.in_flight.get() {
                if pt_in_rect(&state.select_all_rect.get(), x, y) {
                    for row in state.assignable_files.borrow_mut().iter_mut() {
                        row.checked = true;
                    }
                    state.sync_apply_enabled();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                if pt_in_rect(&state.select_none_rect.get(), x, y) {
                    for row in state.assignable_files.borrow_mut().iter_mut() {
                        row.checked = false;
                    }
                    state.sync_apply_enabled();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                let list_rect = state.file_list_rect.get();
                if pt_in_rect(&list_rect, x, y) {
                    let row_h = state.px(28.0).max(22);
                    let rel_y = y - (list_rect.top + state.px(4.0));
                    if rel_y >= 0 {
                        let slot = (rel_y / row_h) as usize;
                        let idx = state.file_scroll.get() as usize + slot;
                        let toggled = {
                            let mut files = state.assignable_files.borrow_mut();
                            if let Some(row) = files.get_mut(idx) {
                                row.checked = !row.checked;
                                true
                            } else {
                                false
                            }
                        };
                        if toggled {
                            state.sync_apply_enabled();
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return LRESULT(0);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let kind = state.kind.get();
            if kind == ActionDialogKind::Assign || kind.is_changelist() {
                let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
                let step = if delta > 0 { -1 } else { 1 };
                state
                    .file_scroll
                    .set((state.file_scroll.get() + step).max(0));
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.forward_command(CANCEL_ACTION_COMMAND);
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let dd = state.dropdown_hwnd.replace(HWND::default());
                if !dd.is_invalid() {
                    let _ = DestroyWindow(dd);
                }
                for (child, prev) in [
                    (state.input, state.prev_input_proc.replace(0)),
                    (state.line, state.prev_line_proc.replace(0)),
                    (state.apply, state.prev_apply_proc.replace(0)),
                    (state.cancel, state.prev_cancel_proc.replace(0)),
                ] {
                    if !child.is_invalid() && prev != 0 {
                        SetWindowLongPtrW(child, GWLP_WNDPROC, prev);
                    }
                }
                for cell in [
                    &state.title_font,
                    &state.body_font,
                    &state.label_font,
                    &state.mono_font,
                ] {
                    let old = cell.replace(HFONT::default());
                    if !old.is_invalid() {
                        let _ = DeleteObject(old.into());
                    }
                }
                let old_brush = state.edit_brush.replace(HBRUSH::default());
                if !old_brush.is_invalid() {
                    let _ = DeleteObject(old_brush.into());
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // Free popup state only after all child controls have finished WM_DESTROY/WM_NCDESTROY.
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub(crate) struct ActionDialogPopup {
    pub(super) hwnd: HWND,
}

impl ActionDialogPopup {
    pub(crate) fn create(owner: HWND) -> windows::core::Result<Self> {
        // SAFETY: Registers popup class once and creates hidden WS_POPUP owned by frame.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(action_dialog_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: ACTION_DIALOG_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut create_state = Some(Box::new(ActionPopupState {
                owner,
                hwnd: HWND::default(),
                dropdown_hwnd: Cell::new(HWND::default()),
                input: HWND::default(),
                line: HWND::default(),
                apply: HWND::default(),
                cancel: HWND::default(),
                prev_input_proc: Cell::new(0),
                prev_line_proc: Cell::new(0),
                prev_apply_proc: Cell::new(0),
                prev_cancel_proc: Cell::new(0),
                kind: Cell::new(ActionDialogKind::Assign),
                file: RefCell::new(String::new()),
                changelist: RefCell::new(String::new()),
                changelist_files: RefCell::new(Vec::new()),
                existing_changelists: RefCell::new(Vec::new()),
                assignable_files: RefCell::new(Vec::new()),
                close_rect: Cell::new(RECT::default()),
                close_hot: Cell::new(false),
                dropdown_btn_rect: Cell::new(RECT::default()),
                dropdown_btn_hot: Cell::new(false),
                dropdown_open: Cell::new(false),
                dropdown_filter_active: Cell::new(false),
                dropdown_hot: Cell::new(None),
                dropdown_scroll: Cell::new(0),
                dropdown_tracking_mouse: Cell::new(false),
                suppress_en_change: Cell::new(false),
                file_list_rect: Cell::new(RECT::default()),
                file_scroll: Cell::new(0),
                hovered_file_row: Cell::new(None),
                select_all_rect: Cell::new(RECT::default()),
                select_none_rect: Cell::new(RECT::default()),
                select_all_hot: Cell::new(false),
                select_none_hot: Cell::new(false),
                input_frame: Cell::new(RECT::default()),
                line_frame: Cell::new(RECT::default()),
                dark: Cell::new(true),
                dpi: Cell::new(GetDpiForWindow(owner).max(96)),
                tracking_mouse: Cell::new(false),
                title_font: Cell::new(HFONT::default()),
                body_font: Cell::new(HFONT::default()),
                label_font: Cell::new(HFONT::default()),
                mono_font: Cell::new(HFONT::default()),
                edit_brush: Cell::new(HBRUSH::default()),
                in_flight: Cell::new(false),
                apply_allowed: Cell::new(true),
            }));
            // Stack-slot ownership transfer prevents double-free if CreateWindowExW fails after WM_NCCREATE.
            let hwnd = CreateWindowExW(
                Default::default(),
                ACTION_DIALOG_CLASS,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                520,
                320,
                Some(owner),
                None,
                Some(instance.into()),
                Some((&mut create_state as *mut Option<Box<ActionPopupState>>).cast::<c_void>()),
            )?;
            Ok(Self { hwnd })
        }
    }

    pub(crate) fn is_visible(&self) -> bool {
        if self.hwnd.is_invalid() {
            return false;
        }
        // SAFETY: Valid owned popup HWND.
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub(crate) fn hide(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND on UI thread.
            unsafe {
                let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
                if !ptr.is_null() {
                    (*ptr).close_dropdown();
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub(crate) fn set_theme(&self, dark: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.dark.set(dark);
            state.recreate_resources();
            apply_dwm_popup_chrome(self.hwnd, dark);
            let dd = state.dropdown_hwnd.get();
            if !dd.is_invalid() {
                apply_dwm_popup_chrome(dd, dark);
                let _ = InvalidateRect(Some(dd), None, true);
            }
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.in_flight.set(!enabled);
            if !enabled {
                state.close_dropdown();
            }
            for control in [state.cancel, state.input, state.line] {
                if !control.is_invalid() {
                    let _ = EnableWindow(control, enabled);
                }
            }
            state.sync_apply_enabled();
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub(crate) fn input_text(&self) -> String {
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return String::new();
            }
            read_window_text((*ptr).input)
        }
    }

    pub(crate) fn line_text(&self) -> String {
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return String::new();
            }
            read_window_text((*ptr).line)
        }
    }

    pub(crate) fn selected_files(&self) -> Vec<String> {
        if self.hwnd.is_invalid() {
            return Vec::new();
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return Vec::new();
            }
            (*ptr).selected_files()
        }
    }

    pub(crate) fn open(&self, req: ActionDialogRequest) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            state.close_dropdown();
            let dpi = GetDpiForWindow(state.owner).max(96);
            let theme_or_dpi_changed =
                state.dpi.replace(dpi) != dpi || state.dark.replace(req.dark) != req.dark;
            state.kind.set(req.kind);
            state.file.replace(req.file.clone());
            state.changelist.replace(req.changelist.clone());
            state.changelist_files.replace(req.changelist_files.clone());
            state.existing_changelists.replace(req.existing_changelists);

            let mut rows: Vec<AssignableFileRow> = req
                .assignable_files
                .into_iter()
                .map(|item| {
                    let checked = item.path == req.file;
                    AssignableFileRow {
                        path: item.path,
                        changelist: item.changelist,
                        checked,
                    }
                })
                .collect();
            if !rows.iter().any(|row| row.checked) && !req.file.is_empty() {
                rows.insert(
                    0,
                    AssignableFileRow {
                        path: req.file.clone(),
                        changelist: req.changelist.clone(),
                        checked: true,
                    },
                );
            }
            let initial_checked_pos = rows.iter().position(|row| row.checked).unwrap_or(0);
            let initial_scroll = if rows.len() > 6 && initial_checked_pos >= 6 {
                (initial_checked_pos + 1 - 6) as i32
            } else {
                0
            };
            state.assignable_files.replace(rows);
            state.file_scroll.set(initial_scroll);
            state.hovered_file_row.set(None);
            state.in_flight.set(false);
            state.apply_allowed.set(true);
            if theme_or_dpi_changed || state.title_font.get().is_invalid() {
                state.recreate_resources();
            }
            apply_dwm_popup_chrome(self.hwnd, req.dark);

            let changelist_action = req.kind.is_changelist();
            let input_value = if changelist_action {
                req.changelist_files.join("; ")
            } else {
                req.changelist
            };
            SendMessageW(
                state.input,
                EM_SETREADONLY,
                Some(WPARAM(usize::from(changelist_action))),
                None,
            );
            let input_w = wide_null(&input_value);
            let line_w = wide_null(&req.initial_line);
            state.suppress_en_change.set(true);
            SetWindowTextW(state.input, PCWSTR(input_w.as_ptr()))?;
            SetWindowTextW(state.line, PCWSTR(line_w.as_ptr()))?;
            state.suppress_en_change.set(false);
            for control in [state.cancel, state.input, state.line] {
                if !control.is_invalid() {
                    let _ = EnableWindow(control, true);
                }
            }

            let (desired_w, desired_h) = state.desired_size();
            let (x, y, w, h) = center_in_owner_work_area(state.owner, desired_w, desired_h);
            SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER)?;
            state.layout();
            state.sync_apply_enabled();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = InvalidateRect(Some(self.hwnd), None, true);

            match req.kind {
                ActionDialogKind::Assign | ActionDialogKind::AssignLine => {
                    let _ = SetFocus(Some(state.input));
                    SendMessageW(state.input, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                }
                ActionDialogKind::Revert
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => {
                    let _ = SetFocus(Some(self.hwnd));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn set_apply_enabled(&self, enabled: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const ActionPopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.apply_allowed.set(enabled);
            state.sync_apply_enabled();
        }
    }

    pub(crate) fn destroy(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Blame parsing & BlameDialogPopup
// ---------------------------------------------------------------------------

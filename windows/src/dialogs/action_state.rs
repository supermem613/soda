use super::*;

pub(super) struct ActionPopupState {
    pub(super) owner: HWND,
    pub(super) hwnd: HWND,
    pub(super) dropdown_hwnd: Cell<HWND>,
    pub(super) input: HWND,
    pub(super) line: HWND,
    pub(super) apply: HWND,
    pub(super) cancel: HWND,
    pub(super) prev_input_proc: Cell<isize>,
    pub(super) prev_line_proc: Cell<isize>,
    pub(super) prev_apply_proc: Cell<isize>,
    pub(super) prev_cancel_proc: Cell<isize>,
    pub(super) kind: Cell<ActionDialogKind>,
    pub(super) file: RefCell<String>,
    pub(super) changelist: RefCell<String>,
    pub(super) changelist_files: RefCell<Vec<String>>,
    pub(super) existing_changelists: RefCell<Vec<String>>,
    pub(super) assignable_files: RefCell<Vec<AssignableFileRow>>,
    pub(super) close_rect: Cell<RECT>,
    pub(super) close_hot: Cell<bool>,
    pub(super) dropdown_btn_rect: Cell<RECT>,
    pub(super) dropdown_btn_hot: Cell<bool>,
    pub(super) dropdown_open: Cell<bool>,
    pub(super) dropdown_filter_active: Cell<bool>,
    pub(super) dropdown_hot: Cell<Option<usize>>,
    pub(super) dropdown_scroll: Cell<i32>,
    pub(super) dropdown_tracking_mouse: Cell<bool>,
    pub(super) suppress_en_change: Cell<bool>,
    pub(super) file_list_rect: Cell<RECT>,
    pub(super) file_scroll: Cell<i32>,
    pub(super) hovered_file_row: Cell<Option<usize>>,
    pub(super) select_all_rect: Cell<RECT>,
    pub(super) select_none_rect: Cell<RECT>,
    pub(super) select_all_hot: Cell<bool>,
    pub(super) select_none_hot: Cell<bool>,
    pub(super) input_frame: Cell<RECT>,
    pub(super) line_frame: Cell<RECT>,
    pub(super) dark: Cell<bool>,
    pub(super) dpi: Cell<u32>,
    pub(super) tracking_mouse: Cell<bool>,
    pub(super) title_font: Cell<HFONT>,
    pub(super) body_font: Cell<HFONT>,
    pub(super) label_font: Cell<HFONT>,
    pub(super) mono_font: Cell<HFONT>,
    pub(super) edit_brush: Cell<HBRUSH>,
    pub(super) in_flight: Cell<bool>,
    pub(super) apply_allowed: Cell<bool>,
}

impl ActionPopupState {
    pub(super) fn scale(&self) -> f32 {
        (self.dpi.get() as f32 / 96.0).max(1.0)
    }

    pub(super) fn px(&self, dips: f32) -> i32 {
        (dips * self.scale()).round() as i32
    }

    pub(super) fn checked_file_count(&self) -> usize {
        self.assignable_files
            .borrow()
            .iter()
            .filter(|row| row.checked)
            .count()
    }

    pub(super) fn selected_files(&self) -> Vec<String> {
        self.assignable_files
            .borrow()
            .iter()
            .filter(|row| row.checked)
            .map(|row| row.path.clone())
            .collect()
    }

    pub(super) fn sync_apply_enabled(&self) {
        if self.apply.is_invalid() {
            return;
        }
        let has_files =
            self.kind.get() != ActionDialogKind::Assign || self.checked_file_count() > 0;
        let enabled = !self.in_flight.get() && self.apply_allowed.get() && has_files;
        // SAFETY: Valid owned child button HWND on UI thread.
        unsafe {
            let _ = EnableWindow(self.apply, enabled);
            let _ = InvalidateRect(Some(self.apply), None, false);
        }
    }

    pub(super) fn dropdown_entries(&self) -> Vec<DropdownEntry> {
        let raw_input = unsafe { read_window_text(self.input) };
        let trimmed = raw_input.trim();
        let needle = trimmed.to_ascii_lowercase();
        let filter_active = self.dropdown_filter_active.get() && !needle.is_empty();
        let current_cl = self.changelist.borrow();
        let existing = self.existing_changelists.borrow();
        let mut entries = Vec::new();
        let mut exact_found = false;
        for name in existing.iter() {
            if name.is_empty() {
                continue;
            }
            if name == trimmed {
                exact_found = true;
            }
            if filter_active && !name.to_ascii_lowercase().contains(&needle) {
                continue;
            }
            entries.push(DropdownEntry {
                name: name.clone(),
                is_create: false,
                is_current_cl: name == current_cl.as_str(),
                is_exact_input: !trimmed.is_empty() && name == trimmed,
            });
        }
        if !trimmed.is_empty() && !exact_found {
            entries.push(DropdownEntry {
                name: trimmed.to_owned(),
                is_create: true,
                is_current_cl: false,
                is_exact_input: true,
            });
        }
        entries
    }

    pub(super) fn position_and_show_dropdown(&self, entries_len: usize) {
        let dd = self.dropdown_hwnd.get();
        if dd.is_invalid() || entries_len == 0 {
            self.close_dropdown();
            return;
        }
        let frame = self.input_frame.get();
        let row_h = self.px(28.0).max(22);
        let visible_rows = entries_len.clamp(1, 6) as i32;
        let dd_h = visible_rows * row_h + self.px(8.0);
        let dd_w = (frame.right - frame.left).max(self.px(220.0));
        let mut anchor_bottom = POINT {
            x: frame.left,
            y: frame.bottom + self.px(3.0),
        };
        let mut anchor_top = POINT {
            x: frame.left,
            y: frame.top - self.px(3.0),
        };
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: Valid popup HWNDs and MONITORINFO struct with cbSize set.
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut anchor_bottom);
            let _ = ClientToScreen(self.hwnd, &mut anchor_top);
            let _ = GetMonitorInfoW(
                MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            );
            let work = monitor.rcWork;
            let x = anchor_bottom
                .x
                .clamp(work.left + 8, (work.right - dd_w - 8).max(work.left + 8));
            let y = if anchor_bottom.y + dd_h <= work.bottom - 8 {
                anchor_bottom.y
            } else {
                (anchor_top.y - dd_h).max(work.top + 8)
            };
            apply_dwm_popup_chrome(dd, self.dark.get());
            let _ = SetWindowPos(dd, None, x, y, dd_w, dd_h, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = ShowWindow(dd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(dd), None, false);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub(super) fn open_dropdown(&self, filter_active: bool) {
        if !matches!(
            self.kind.get(),
            ActionDialogKind::Assign | ActionDialogKind::AssignLine
        ) {
            return;
        }
        self.dropdown_filter_active.set(filter_active);
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        self.dropdown_open.set(true);
        let initial_hot = entries
            .iter()
            .position(|entry| entry.is_exact_input)
            .or(Some(0));
        self.dropdown_hot.set(initial_hot);
        let max_scroll = entries.len().saturating_sub(6) as i32;
        let scroll = initial_hot
            .map(|idx| (idx as i32).saturating_sub(5).clamp(0, max_scroll))
            .unwrap_or(0);
        self.dropdown_scroll.set(scroll);
        self.position_and_show_dropdown(entries.len());
    }

    pub(super) fn refresh_dropdown_after_edit(&self) {
        if !self.dropdown_open.get() {
            return;
        }
        self.dropdown_filter_active.set(true);
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        let hot = self
            .dropdown_hot
            .get()
            .map(|idx| idx.min(entries.len().saturating_sub(1)))
            .or(Some(0));
        self.dropdown_hot.set(hot);
        let max_scroll = entries.len().saturating_sub(6) as i32;
        self.dropdown_scroll
            .set(self.dropdown_scroll.get().clamp(0, max_scroll));
        self.position_and_show_dropdown(entries.len());
    }

    pub(super) fn close_dropdown(&self) {
        let was_open = self.dropdown_open.replace(false);
        self.dropdown_filter_active.set(false);
        self.dropdown_hot.set(None);
        let dd = self.dropdown_hwnd.get();
        if !dd.is_invalid() {
            // SAFETY: Valid owned dropdown popup HWND on UI thread.
            unsafe {
                let _ = ShowWindow(dd, SW_HIDE);
            }
        }
        if was_open && !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND on UI thread.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn pick_dropdown_entry(&self, idx: usize) {
        let entries = self.dropdown_entries();
        let Some(entry) = entries.get(idx) else {
            self.close_dropdown();
            return;
        };
        let wide = wide_null(&entry.name);
        self.suppress_en_change.set(true);
        // SAFETY: Valid owned child EDIT HWND on UI thread.
        unsafe {
            let _ = SetWindowTextW(self.input, PCWSTR(wide.as_ptr()));
            let _ = SetFocus(Some(self.input));
            let end = entry.name.encode_utf16().count();
            SendMessageW(
                self.input,
                EM_SETSEL,
                Some(WPARAM(end)),
                Some(LPARAM(end as isize)),
            );
        }
        self.suppress_en_change.set(false);
        self.close_dropdown();
    }

    pub(super) fn move_dropdown_selection(&self, delta: i32) {
        let entries = self.dropdown_entries();
        if entries.is_empty() {
            self.close_dropdown();
            return;
        }
        let last = entries.len().saturating_sub(1) as i32;
        let next = match self.dropdown_hot.get() {
            Some(current) => (current as i32 + delta).clamp(0, last) as usize,
            None => {
                if delta >= 0 {
                    0
                } else {
                    last as usize
                }
            }
        };
        self.dropdown_hot.set(Some(next));
        let visible = entries.len().min(6) as i32;
        let mut scroll = self.dropdown_scroll.get();
        if (next as i32) < scroll {
            scroll = next as i32;
        } else if (next as i32) >= scroll + visible {
            scroll = (next as i32) - visible + 1;
        }
        let max_scroll = entries.len().saturating_sub(6) as i32;
        self.dropdown_scroll.set(scroll.clamp(0, max_scroll));
        let dd = self.dropdown_hwnd.get();
        if !dd.is_invalid() {
            // SAFETY: Valid owned dropdown popup HWND on UI thread.
            unsafe {
                let _ = InvalidateRect(Some(dd), None, false);
            }
        }
    }

    pub(super) fn recreate_resources(&self) {
        let dpi = self.dpi.get().max(96) as i32;
        let palette = dialog_palette(self.dark.get());
        // SAFETY: STA owns all popup fonts and brushes.
        unsafe {
            for cell in [
                &self.title_font,
                &self.body_font,
                &self.label_font,
                &self.mono_font,
            ] {
                let old = cell.replace(HFONT::default());
                if !old.is_invalid() {
                    let _ = DeleteObject(old.into());
                }
            }
            let old_brush = self.edit_brush.replace(HBRUSH::default());
            if !old_brush.is_invalid() {
                let _ = DeleteObject(old_brush.into());
            }
            let title = make_gdi_font(dpi, 11, 600, "Segoe UI");
            let body = make_gdi_font(dpi, 9, 400, "Segoe UI");
            let label = make_gdi_font(dpi, 8, 600, "Segoe UI");
            let mono = make_gdi_font(dpi, 9, 400, "Consolas");
            self.title_font.set(title);
            self.body_font.set(body);
            self.label_font.set(label);
            self.mono_font.set(mono);
            self.edit_brush.set(CreateSolidBrush(palette.raised));
            for edit in [self.input, self.line] {
                if !edit.is_invalid() && !body.is_invalid() {
                    SendMessageW(
                        edit,
                        WM_SETFONT,
                        Some(WPARAM(body.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
            }
        }
    }

    pub(super) fn desired_size(&self) -> (i32, i32) {
        let kind = self.kind.get();
        let width_dips = match kind {
            ActionDialogKind::Assign => 540.0,
            _ => 500.0,
        };
        let height_dips = match kind {
            ActionDialogKind::Assign => {
                let rows = self.assignable_files.borrow().len().clamp(1, 6) as f32;
                232.0 + rows * 28.0
            }
            ActionDialogKind::AssignLine => 232.0,
            ActionDialogKind::Revert => 228.0,
            ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                let rows = self.changelist_files.borrow().len().clamp(1, 7) as f32;
                214.0 + rows * 24.0
            }
        };
        (self.px(width_dips), self.px(height_dips))
    }

    pub(super) fn layout(&self) {
        let mut rect = RECT::default();
        // SAFETY: Valid popup HWND on UI thread.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let pad = self.px(20.0);
        let header_h = self.px(50.0);
        let footer_h = self.px(56.0);
        let close_sz = self.px(28.0);
        self.close_rect.set(RECT {
            left: rect.right - self.px(12.0) - close_sz,
            top: (header_h - close_sz) / 2,
            right: rect.right - self.px(12.0),
            bottom: (header_h + close_sz) / 2,
        });

        let kind = self.kind.get();
        let body_top = header_h + self.px(14.0);
        let body_w = (rect.right - pad * 2).max(120);
        let drop_btn_w = self.px(30.0);

        let mut input_frame = RECT::default();
        let mut line_frame = RECT::default();
        let mut dropdown_btn_rect = RECT::default();
        let mut file_list_rect = RECT::default();
        let mut select_all_rect = RECT::default();
        let mut select_none_rect = RECT::default();

        match kind {
            ActionDialogKind::Assign => {
                let field_top = body_top + self.px(18.0);
                let field_h = self.px(34.0);
                input_frame = RECT {
                    left: pad,
                    top: field_top,
                    right: pad + body_w,
                    bottom: field_top + field_h,
                };
                dropdown_btn_rect = RECT {
                    left: input_frame.right - drop_btn_w,
                    top: input_frame.top + 1,
                    right: input_frame.right - 1,
                    bottom: input_frame.bottom - 1,
                };
                let section_top = input_frame.bottom + self.px(16.0);
                let link_h = self.px(20.0);
                let clear_w = self.px(42.0);
                let all_w = self.px(64.0);
                let link_gap = self.px(6.0);
                select_none_rect = RECT {
                    left: pad + body_w - clear_w,
                    top: section_top,
                    right: pad + body_w,
                    bottom: section_top + link_h,
                };
                select_all_rect = RECT {
                    left: select_none_rect.left - link_gap - all_w,
                    top: section_top,
                    right: select_none_rect.left - link_gap,
                    bottom: section_top + link_h,
                };
                let list_top = section_top + link_h + self.px(6.0);
                let list_bottom = (rect.bottom - footer_h - self.px(14.0)).max(list_top + 36);
                file_list_rect = RECT {
                    left: pad,
                    top: list_top,
                    right: pad + body_w,
                    bottom: list_bottom,
                };
            }
            ActionDialogKind::AssignLine => {
                let field_top = body_top + self.px(56.0);
                let field_h = self.px(34.0);
                let gap = self.px(12.0);
                let line_w = self.px(136.0);
                let cl_w = (body_w - line_w - gap).max(140);
                input_frame = RECT {
                    left: pad,
                    top: field_top,
                    right: pad + cl_w,
                    bottom: field_top + field_h,
                };
                dropdown_btn_rect = RECT {
                    left: input_frame.right - drop_btn_w,
                    top: input_frame.top + 1,
                    right: input_frame.right - 1,
                    bottom: input_frame.bottom - 1,
                };
                line_frame = RECT {
                    left: input_frame.right + gap,
                    top: field_top,
                    right: pad + body_w,
                    bottom: field_top + field_h,
                };
            }
            ActionDialogKind::Revert => {}
            ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                let list_top = body_top + self.px(54.0);
                let list_bottom = (rect.bottom - footer_h - self.px(14.0)).max(list_top + 48);
                file_list_rect = RECT {
                    left: pad,
                    top: list_top,
                    right: pad + body_w,
                    bottom: list_bottom,
                };
            }
        }
        self.input_frame.set(input_frame);
        self.line_frame.set(line_frame);
        self.dropdown_btn_rect.set(dropdown_btn_rect);
        self.file_list_rect.set(file_list_rect);
        self.select_all_rect.set(select_all_rect);
        self.select_none_rect.set(select_none_rect);

        let inset_x = self.px(10.0);
        let inset_y = self.px(7.0);
        // SAFETY: Valid owned child controls of this popup.
        unsafe {
            match kind {
                ActionDialogKind::Assign => {
                    let _ = MoveWindow(
                        self.input,
                        input_frame.left + inset_x,
                        input_frame.top + inset_y,
                        (dropdown_btn_rect.left - input_frame.left - inset_x - self.px(4.0))
                            .max(20),
                        (input_frame.bottom - input_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = ShowWindow(self.input, SW_SHOW);
                    let _ = ShowWindow(self.line, SW_HIDE);
                }
                ActionDialogKind::AssignLine => {
                    let _ = MoveWindow(
                        self.input,
                        input_frame.left + inset_x,
                        input_frame.top + inset_y,
                        (dropdown_btn_rect.left - input_frame.left - inset_x - self.px(4.0))
                            .max(20),
                        (input_frame.bottom - input_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = MoveWindow(
                        self.line,
                        line_frame.left + inset_x,
                        line_frame.top + inset_y,
                        (line_frame.right - line_frame.left - inset_x * 2).max(20),
                        (line_frame.bottom - line_frame.top - inset_y * 2).max(16),
                        true,
                    );
                    let _ = ShowWindow(self.input, SW_SHOW);
                    let _ = ShowWindow(self.line, SW_SHOW);
                }
                ActionDialogKind::Revert
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => {
                    // Keep input off-layout while hidden so live probes can still read
                    // read-only changelist membership text from ACTION_INPUT_CONTROL.
                    let _ = ShowWindow(self.input, SW_HIDE);
                    let _ = ShowWindow(self.line, SW_HIDE);
                }
            }

            let btn_h = self.px(32.0);
            let btn_y = rect.bottom - footer_h + (footer_h - btn_h) / 2;
            let primary_w = match kind {
                ActionDialogKind::Assign
                | ActionDialogKind::RevertChangelist
                | ActionDialogKind::SubmitChangelist => self.px(138.0),
                _ => self.px(116.0),
            };
            let cancel_w = self.px(84.0);
            let gap = self.px(8.0);
            let primary_x = rect.right - pad - primary_w;
            let cancel_x = primary_x - gap - cancel_w;
            let _ = MoveWindow(self.apply, primary_x, btn_y, primary_w, btn_h, true);
            let _ = MoveWindow(self.cancel, cancel_x, btn_y, cancel_w, btn_h, true);
            let _ = ShowWindow(self.apply, SW_SHOW);
            let _ = ShowWindow(self.cancel, SW_SHOW);
        }
    }

    pub(super) fn paint_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let scale = self.scale();
        let pad = self.px(20.0);
        let header_h = self.px(50.0);
        let footer_h = self.px(56.0);
        let kind = self.kind.get();

        // SAFETY: All GDI objects belong to this popup and are cleaned up on this thread.
        unsafe {
            let bg = CreateSolidBrush(palette.surface);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());

            let header_rect = RECT {
                left: 0,
                top: 0,
                right: rect.right,
                bottom: header_h,
            };
            let hdr_brush = CreateSolidBrush(palette.header);
            FillRect(hdc, &header_rect, hdr_brush);
            let _ = DeleteObject(hdr_brush.into());

            let div_brush = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h - 1,
                    right: rect.right,
                    bottom: header_h,
                },
                div_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom - footer_h + 1,
                },
                div_brush,
            );
            let _ = DeleteObject(div_brush.into());

            // Header title + badge pill.
            let title_text =
                if kind == ActionDialogKind::Assign && self.assignable_files.borrow().len() > 1 {
                    "Assign files to changelist"
                } else {
                    kind.title()
                };
            SetBkMode(hdc, TRANSPARENT);
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut title_calc = RECT {
                left: pad,
                top: 0,
                right: rect.right - self.px(140.0),
                bottom: header_h,
            };
            let _ = draw_text_str(
                hdc,
                title_text,
                &mut title_calc,
                windows::Win32::Graphics::Gdi::DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let mut title_rect = RECT {
                left: pad,
                top: 0,
                right: (title_calc.right + self.px(4.0)).min(rect.right - self.px(140.0)),
                bottom: header_h,
            };
            let _ = draw_text_str(
                hdc,
                title_text,
                &mut title_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(hdc, prev_font);

            let badge_x = title_rect.right + self.px(10.0);
            let cl_badge = format!("[{}]", self.changelist.borrow());
            let (badge_bg, badge_fg) = if kind.is_destructive() {
                (palette.danger_tint, palette.danger)
            } else {
                (palette.badge_bg, palette.badge_text)
            };
            let badge_w = draw_pill(
                hdc,
                self.label_font.get(),
                badge_x,
                header_h / 2,
                &cl_badge,
                (badge_bg, badge_fg),
                scale,
            );
            if kind.is_changelist() {
                let count = self.changelist_files.borrow().len();
                let count_text = if count == 1 {
                    "1 file".to_owned()
                } else {
                    format!("{count} files")
                };
                let _ = draw_pill(
                    hdc,
                    self.label_font.get(),
                    badge_x + badge_w + self.px(6.0),
                    header_h / 2,
                    &count_text,
                    (palette.raised, palette.muted),
                    scale,
                );
            }

            // Close X button.
            let close_rect = self.close_rect.get();
            if self.close_hot.get() {
                draw_rounded_box(hdc, &close_rect, self.px(6.0), palette.hover, palette.hover);
            }
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(
                hdc,
                if self.close_hot.get() {
                    palette.text
                } else {
                    palette.muted
                },
            );
            let mut xr = close_rect;
            let _ = draw_text_str(
                hdc,
                "\u{00D7}",
                &mut xr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, prev_font);

            // Body content.
            let body_top = header_h + self.px(14.0);
            let focused = GetFocus();

            match kind {
                ActionDialogKind::Assign => {
                    // Target changelist editable dropdown frame.
                    let input_frame = self.input_frame.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: input_frame.left,
                        top: input_frame.top - self.px(18.0),
                        right: input_frame.right,
                        bottom: input_frame.top - self.px(2.0),
                    };
                    let _ = draw_text_str(
                        hdc,
                        "TARGET CHANGELIST (SELECT OR TYPE NEW)",
                        &mut lr,
                        DT_LEFT | DT_SINGLELINE,
                    );
                    SelectObject(hdc, prev_font);

                    let cl_border = if focused == self.input || self.dropdown_open.get() {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &input_frame, self.px(6.0), palette.raised, cl_border);
                    self.paint_dropdown_button(hdc, &palette);

                    // Multi-file section header.
                    let files = self.assignable_files.borrow();
                    let checked = files.iter().filter(|row| row.checked).count();
                    let all_rect = self.select_all_rect.get();
                    let none_rect = self.select_none_rect.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let section_label =
                        format!("FILES TO ASSIGN  ({checked} of {} selected)", files.len());
                    let mut slr = RECT {
                        left: pad,
                        top: all_rect.top,
                        right: all_rect.left - self.px(8.0),
                        bottom: all_rect.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &section_label,
                        &mut slr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );

                    // Select all / Clear buttons.
                    for (btn_rect, text, hot) in [
                        (all_rect, "Select all", self.select_all_hot.get()),
                        (none_rect, "Clear", self.select_none_hot.get()),
                    ] {
                        if hot {
                            draw_rounded_box(
                                hdc,
                                &btn_rect,
                                self.px(4.0),
                                palette.hover,
                                palette.hover,
                            );
                        }
                        SetTextColor(
                            hdc,
                            if hot {
                                palette.accent
                            } else {
                                palette.badge_text
                            },
                        );
                        let mut br = btn_rect;
                        let _ = draw_text_str(
                            hdc,
                            text,
                            &mut br,
                            windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    SelectObject(hdc, prev_font);

                    // Checkable file list.
                    let list_rect = self.file_list_rect.get();
                    draw_rounded_box(
                        hdc,
                        &list_rect,
                        self.px(6.0),
                        palette.raised,
                        palette.border,
                    );
                    let row_h = self.px(28.0).max(22);
                    let visible_rows =
                        ((list_rect.bottom - list_rect.top - self.px(8.0)) / row_h).max(1) as usize;
                    let max_scroll = files.len().saturating_sub(visible_rows) as i32;
                    let scroll = self.file_scroll.get().clamp(0, max_scroll);
                    self.file_scroll.set(scroll);
                    let has_scrollbar = files.len() > visible_rows;
                    let content_right = if has_scrollbar {
                        list_rect.right - self.px(12.0)
                    } else {
                        list_rect.right - self.px(6.0)
                    };
                    let hovered_row = self.hovered_file_row.get();
                    let box_sz = self.px(15.0).max(12);

                    for (slot, row) in files
                        .iter()
                        .skip(scroll as usize)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let ry = list_rect.top + self.px(4.0) + (slot as i32) * row_h;
                        let row_rect = RECT {
                            left: list_rect.left + 2,
                            top: ry,
                            right: content_right,
                            bottom: ry + row_h,
                        };
                        let bg_color = if hovered_row == Some(slot) {
                            Some(palette.hover)
                        } else if row.checked {
                            Some(palette.selected)
                        } else if slot % 2 == 1 {
                            Some(palette.row_alt)
                        } else {
                            None
                        };
                        if let Some(fill) = bg_color {
                            let rb = CreateSolidBrush(fill);
                            FillRect(hdc, &row_rect, rb);
                            let _ = DeleteObject(rb.into());
                        }

                        // Checkbox.
                        let cb = RECT {
                            left: list_rect.left + self.px(10.0),
                            top: ry + (row_h - box_sz) / 2,
                            right: list_rect.left + self.px(10.0) + box_sz,
                            bottom: ry + (row_h + box_sz) / 2,
                        };
                        if row.checked {
                            draw_rounded_box(
                                hdc,
                                &cb,
                                self.px(4.0),
                                palette.accent,
                                palette.accent,
                            );
                            draw_checkmark(hdc, &cb, palette.accent_text, scale);
                        } else {
                            draw_rounded_box(
                                hdc,
                                &cb,
                                self.px(4.0),
                                palette.surface,
                                palette.border,
                            );
                        }

                        // Right-aligned changelist tag.
                        let mut path_right = content_right - self.px(8.0);
                        if !row.changelist.is_empty() {
                            let tag = format!("[{}]", row.changelist);
                            let prev = SelectObject(hdc, self.label_font.get().into());
                            let mut calc = RECT {
                                left: 0,
                                top: 0,
                                right: self.px(140.0),
                                bottom: self.px(18.0),
                            };
                            let _ = draw_text_str(
                                hdc,
                                &tag,
                                &mut calc,
                                windows::Win32::Graphics::Gdi::DT_CALCRECT
                                    | DT_SINGLELINE
                                    | DT_NOPREFIX,
                            );
                            SelectObject(hdc, prev);
                            let pill_w = (calc.right - calc.left) + self.px(14.0);
                            let pill_x = content_right - self.px(6.0) - pill_w;
                            if pill_x > cb.right + self.px(80.0) {
                                let pill_colors = if row.checked {
                                    (palette.badge_bg, palette.badge_text)
                                } else {
                                    (palette.surface, palette.muted)
                                };
                                let _ = draw_pill(
                                    hdc,
                                    self.label_font.get(),
                                    pill_x,
                                    ry + row_h / 2,
                                    &tag,
                                    pill_colors,
                                    scale,
                                );
                                path_right = pill_x - self.px(8.0);
                            }
                        }

                        // File path.
                        let prev = SelectObject(hdc, self.mono_font.get().into());
                        SetTextColor(hdc, palette.text);
                        let mut pr = RECT {
                            left: cb.right + self.px(9.0),
                            top: ry,
                            right: path_right,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.path,
                            &mut pr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);
                    }

                    // Thin scrollbar thumb when list overflows.
                    if has_scrollbar {
                        let track_h = (list_rect.bottom - list_rect.top - self.px(8.0)).max(20);
                        let thumb_h = ((visible_rows as f32 / files.len() as f32) * track_h as f32)
                            .round()
                            .max(self.px(20.0) as f32) as i32;
                        let thumb_y = list_rect.top
                            + self.px(4.0)
                            + ((scroll as f32 / max_scroll.max(1) as f32)
                                * (track_h - thumb_h) as f32)
                                .round() as i32;
                        let thumb = RECT {
                            left: list_rect.right - self.px(7.0),
                            top: thumb_y,
                            right: list_rect.right - self.px(3.0),
                            bottom: thumb_y + thumb_h,
                        };
                        draw_rounded_box(hdc, &thumb, self.px(4.0), palette.border, palette.border);
                    }
                }
                ActionDialogKind::AssignLine => {
                    // File path subtitle pill.
                    let file_bar = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: body_top + self.px(28.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &file_bar,
                        self.px(6.0),
                        palette.raised,
                        palette.divider,
                    );
                    let prev_font = SelectObject(hdc, self.mono_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let mut fr = RECT {
                        left: file_bar.left + self.px(10.0),
                        top: file_bar.top,
                        right: file_bar.right - self.px(10.0),
                        bottom: file_bar.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &self.file.borrow(),
                        &mut fr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev_font);

                    // Field labels + rounded input frames.
                    let input_frame = self.input_frame.get();
                    let prev_font = SelectObject(hdc, self.label_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: input_frame.left,
                        top: input_frame.top - self.px(18.0),
                        right: input_frame.right,
                        bottom: input_frame.top - self.px(2.0),
                    };
                    let _ =
                        draw_text_str(hdc, "TARGET CHANGELIST", &mut lr, DT_LEFT | DT_SINGLELINE);
                    let cl_border = if focused == self.input || self.dropdown_open.get() {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &input_frame, self.px(6.0), palette.raised, cl_border);
                    self.paint_dropdown_button(hdc, &palette);

                    let line_frame = self.line_frame.get();
                    let mut llr = RECT {
                        left: line_frame.left,
                        top: line_frame.top - self.px(18.0),
                        right: line_frame.right,
                        bottom: line_frame.top - self.px(2.0),
                    };
                    let _ = draw_text_str(hdc, "WORKTREE LINE", &mut llr, DT_LEFT | DT_SINGLELINE);
                    let ln_border = if focused == self.line {
                        palette.accent
                    } else {
                        palette.border
                    };
                    draw_rounded_box(hdc, &line_frame, self.px(6.0), palette.raised, ln_border);
                    SelectObject(hdc, prev_font);
                }
                ActionDialogKind::Revert => {
                    let card = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: rect.bottom - footer_h - self.px(16.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &card,
                        self.px(8.0),
                        palette.danger_tint,
                        palette.danger_border,
                    );
                    let prev_font = SelectObject(hdc, self.body_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let msg = format!(
                        "Discard all working changes in this file and restore it to its base revision?\n\n{}",
                        self.file.borrow()
                    );
                    let mut mr = RECT {
                        left: card.left + self.px(14.0),
                        top: card.top + self.px(12.0),
                        right: card.right - self.px(14.0),
                        bottom: card.bottom - self.px(12.0),
                    };
                    let _ = draw_text_str(hdc, &msg, &mut mr, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                    SelectObject(hdc, prev_font);
                }
                ActionDialogKind::RevertChangelist | ActionDialogKind::SubmitChangelist => {
                    let is_revert = kind == ActionDialogKind::RevertChangelist;
                    let banner = RECT {
                        left: pad,
                        top: body_top,
                        right: rect.right - pad,
                        bottom: body_top + self.px(42.0),
                    };
                    draw_rounded_box(
                        hdc,
                        &banner,
                        self.px(6.0),
                        if is_revert {
                            palette.danger_tint
                        } else {
                            palette.badge_bg
                        },
                        if is_revert {
                            palette.danger_border
                        } else {
                            palette.border
                        },
                    );
                    let prev_font = SelectObject(hdc, self.body_font.get().into());
                    SetTextColor(hdc, palette.text);
                    let summary = if is_revert {
                        format!(
                            "Discard working changes in all {} file(s) listed below.",
                            self.changelist_files.borrow().len()
                        )
                    } else {
                        format!(
                            "Create a local commit containing all {} file(s) listed below.",
                            self.changelist_files.borrow().len()
                        )
                    };
                    let mut sr = RECT {
                        left: banner.left + self.px(12.0),
                        top: banner.top,
                        right: banner.right - self.px(12.0),
                        bottom: banner.bottom,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &summary,
                        &mut sr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev_font);

                    let list_rect = self.file_list_rect.get();
                    draw_rounded_box(
                        hdc,
                        &list_rect,
                        self.px(6.0),
                        palette.raised,
                        palette.border,
                    );
                    let files = self.changelist_files.borrow();
                    let row_h = self.px(24.0).max(18);
                    let visible_rows =
                        ((list_rect.bottom - list_rect.top - self.px(8.0)) / row_h).max(1) as usize;
                    let max_scroll = files.len().saturating_sub(visible_rows) as i32;
                    let scroll = self.file_scroll.get().clamp(0, max_scroll);
                    self.file_scroll.set(scroll);
                    let prev_font = SelectObject(hdc, self.mono_font.get().into());
                    for (slot, file) in files
                        .iter()
                        .skip(scroll as usize)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let ry = list_rect.top + self.px(4.0) + (slot as i32) * row_h;
                        if slot % 2 == 1 {
                            let rb = CreateSolidBrush(palette.row_alt);
                            FillRect(
                                hdc,
                                &RECT {
                                    left: list_rect.left + 2,
                                    top: ry,
                                    right: list_rect.right - 2,
                                    bottom: ry + row_h,
                                },
                                rb,
                            );
                            let _ = DeleteObject(rb.into());
                        }
                        let dot = RECT {
                            left: list_rect.left + self.px(10.0),
                            top: ry + (row_h - self.px(6.0)) / 2,
                            right: list_rect.left + self.px(16.0),
                            bottom: ry + (row_h + self.px(6.0)) / 2,
                        };
                        let dot_color = if is_revert {
                            palette.danger
                        } else {
                            palette.accent
                        };
                        draw_rounded_box(hdc, &dot, self.px(6.0), dot_color, dot_color);
                        SetTextColor(hdc, palette.text);
                        let mut fr = RECT {
                            left: dot.right + self.px(8.0),
                            top: ry,
                            right: list_rect.right - self.px(10.0),
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            file,
                            &mut fr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                    }
                    SelectObject(hdc, prev_font);
                }
            }

            // Footer keyboard hint.
            let prev_font = SelectObject(hdc, self.label_font.get().into());
            SetTextColor(hdc, palette.muted);
            let hint = if self.in_flight.get() {
                "Applying action..."
            } else if kind == ActionDialogKind::Assign && self.checked_file_count() == 0 {
                "Select at least one file"
            } else if matches!(
                kind,
                ActionDialogKind::Assign | ActionDialogKind::AssignLine
            ) {
                "Down for list  |  Enter to confirm  |  Esc to cancel"
            } else {
                "Enter to confirm  |  Esc to cancel"
            };
            let mut hr = RECT {
                left: pad,
                top: rect.bottom - footer_h,
                right: rect.right - self.px(250.0),
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                hint,
                &mut hr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(hdc, prev_font);

            // Outer hairline border.
            let border_brush = CreateSolidBrush(palette.border);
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

    unsafe fn paint_dropdown_button(&self, hdc: HDC, palette: &DialogPalette) {
        let btn = self.dropdown_btn_rect.get();
        if btn.right <= btn.left {
            return;
        }
        // SAFETY: Valid paint HDC and GDI brushes cleaned up locally.
        unsafe {
            if self.dropdown_btn_hot.get() || self.dropdown_open.get() {
                let fill = if self.dropdown_open.get() {
                    palette.selected
                } else {
                    palette.hover
                };
                draw_rounded_box(hdc, &btn, self.px(4.0), fill, fill);
            }
            let div = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: btn.left,
                    top: btn.top + self.px(5.0),
                    right: btn.left + 1,
                    bottom: btn.bottom - self.px(5.0),
                },
                div,
            );
            let _ = DeleteObject(div.into());
            let color = if self.dropdown_open.get() || self.dropdown_btn_hot.get() {
                palette.text
            } else {
                palette.muted
            };
            draw_chevron(hdc, &btn, self.dropdown_open.get(), color, self.scale());
        }
    }
}

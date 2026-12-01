use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BlameRow {
    pub line: String,
    pub source: String,
    pub sha: String,
    pub short_sha: String,
    pub author: String,
    pub email: String,
    pub date: String,
    pub summary: String,
    pub uncommitted: bool,
    pub same_commit_as_prev: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ParsedBlame {
    pub side_label: String,
    pub file: String,
    pub changelist: String,
    pub rows: Vec<BlameRow>,
    pub message: Option<String>,
}

pub(crate) fn parse_blame_text(raw: &str) -> ParsedBlame {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedBlame {
            message: Some("Loading blame...".to_owned()),
            ..Default::default()
        };
    }

    let mut lines = raw.lines();
    let Some(header) = lines.next() else {
        return ParsedBlame {
            message: Some(trimmed.to_owned()),
            ..Default::default()
        };
    };

    let Some(rest) = header.strip_prefix("Blame ") else {
        return ParsedBlame {
            message: Some(trimmed.to_owned()),
            ..Default::default()
        };
    };

    // Header format: "Blame <side> — <file> [<cl>]"
    let (side_label, file, changelist) = if let Some((side, tail)) = rest.split_once(" \u{2014} ") {
        if let Some((f, cl_part)) = tail.rsplit_once(" [") {
            (
                side.trim().to_owned(),
                f.trim().to_owned(),
                cl_part.trim_end_matches(']').to_owned(),
            )
        } else {
            (
                side.trim().to_owned(),
                tail.trim().to_owned(),
                String::new(),
            )
        }
    } else {
        (rest.trim().to_owned(), String::new(), String::new())
    };

    let mut rows = Vec::new();
    let mut prev_key: Option<String> = None;
    let remaining: Vec<&str> = lines.collect();
    if remaining.len() == 1 && remaining[0].trim() == "This source side is empty." {
        return ParsedBlame {
            side_label,
            file,
            changelist,
            rows,
            message: Some("This source side is empty.".to_owned()),
        };
    }

    let mut idx = 0;
    while idx < remaining.len() {
        let code_line = remaining[idx];
        let Some((line_no, source)) = code_line.split_once(": ") else {
            idx += 1;
            continue;
        };
        let meta = remaining.get(idx + 1).copied().unwrap_or("");
        idx += 2;

        let (sha, short_sha, author, email, date, summary, uncommitted, commit_key) =
            if meta.trim() == "Uncommitted in this source" || meta.is_empty() {
                (
                    String::new(),
                    "Local".to_owned(),
                    "Uncommitted".to_owned(),
                    String::new(),
                    String::new(),
                    "Uncommitted in this source".to_owned(),
                    true,
                    "__uncommitted__".to_owned(),
                )
            } else {
                parse_blame_meta_line(meta)
            };

        let same_commit_as_prev = prev_key.as_deref() == Some(commit_key.as_str());
        prev_key = Some(commit_key);

        rows.push(BlameRow {
            line: line_no.trim().to_owned(),
            source: source.to_owned(),
            sha,
            short_sha,
            author,
            email,
            date,
            summary,
            uncommitted,
            same_commit_as_prev,
        });
    }

    let message = if rows.is_empty() {
        Some(trimmed.to_owned())
    } else {
        None
    };

    ParsedBlame {
        side_label,
        file,
        changelist,
        rows,
        message,
    }
}

fn parse_blame_meta_line(
    meta: &str,
) -> (String, String, String, String, String, String, bool, String) {
    // Format: "<sha> <author> <<email>> <date> <summary>"
    let mut parts = meta.splitn(2, ' ');
    let sha = parts.next().unwrap_or("").trim().to_owned();
    let rest = parts.next().unwrap_or("").trim();
    let short_sha: String = sha.chars().take(7).collect();

    let (author, email, after_email) = if let Some((before_lt, after_lt)) = rest.split_once(" <") {
        if let Some((em, tail)) = after_lt.split_once('>') {
            (
                before_lt.trim().to_owned(),
                em.trim().to_owned(),
                tail.trim(),
            )
        } else {
            (rest.to_owned(), String::new(), "")
        }
    } else {
        (rest.to_owned(), String::new(), "")
    };

    let (date, summary) = if let Some((d, s)) = after_email.split_once(' ') {
        (d.trim().to_owned(), s.trim().to_owned())
    } else {
        (after_email.trim().to_owned(), String::new())
    };
    let short_date = date.get(..10).unwrap_or(&date).to_owned();
    let key = sha.clone();
    (
        sha, short_sha, author, email, short_date, summary, false, key,
    )
}

pub(crate) fn filter_blame_rows(rows: &[BlameRow], query: &str) -> Vec<usize> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return (0..rows.len()).collect();
    }
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            row.source.to_ascii_lowercase().contains(&needle)
                || row.author.to_ascii_lowercase().contains(&needle)
                || row.sha.to_ascii_lowercase().contains(&needle)
                || row.summary.to_ascii_lowercase().contains(&needle)
                || row.line.contains(&needle)
                || row.date.contains(&needle)
        })
        .map(|(i, _)| i)
        .collect()
}

struct BlamePopupState {
    owner: HWND,
    hwnd: HWND,
    raw_edit: HWND,
    filter_edit: HWND,
    copy_btn: HWND,
    close_btn: HWND,
    prev_filter_proc: Cell<isize>,
    prev_copy_proc: Cell<isize>,
    prev_close_proc: Cell<isize>,
    raw_text: RefCell<String>,
    parsed: RefCell<ParsedBlame>,
    filtered_indices: RefCell<Vec<usize>>,
    scroll_row: Cell<usize>,
    selected_visible: Cell<Option<usize>>,
    hovered_visible: Cell<Option<usize>>,
    copied_flash: Cell<bool>,
    dark: Cell<bool>,
    dpi: Cell<u32>,
    tracking_mouse: Cell<bool>,
    filter_frame: Cell<RECT>,
    table_rect: Cell<RECT>,
    title_font: Cell<HFONT>,
    body_font: Cell<HFONT>,
    label_font: Cell<HFONT>,
    mono_font: Cell<HFONT>,
    mono_bold_font: Cell<HFONT>,
    edit_brush: Cell<HBRUSH>,
}

impl BlamePopupState {
    fn scale(&self) -> f32 {
        (self.dpi.get() as f32 / 96.0).max(1.0)
    }

    fn px(&self, dips: f32) -> i32 {
        (dips * self.scale()).round() as i32
    }

    fn row_height(&self) -> i32 {
        self.px(23.0).max(18)
    }

    fn recreate_resources(&self) {
        let dpi = self.dpi.get().max(96) as i32;
        let palette = dialog_palette(self.dark.get());
        // SAFETY: STA owns all popup fonts and brushes.
        unsafe {
            for cell in [
                &self.title_font,
                &self.body_font,
                &self.label_font,
                &self.mono_font,
                &self.mono_bold_font,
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
            let mono_bold = make_gdi_font(dpi, 9, 600, "Consolas");
            self.title_font.set(title);
            self.body_font.set(body);
            self.label_font.set(label);
            self.mono_font.set(mono);
            self.mono_bold_font.set(mono_bold);
            self.edit_brush.set(CreateSolidBrush(palette.raised));
            if !self.filter_edit.is_invalid() && !body.is_invalid() {
                SendMessageW(
                    self.filter_edit,
                    WM_SETFONT,
                    Some(WPARAM(body.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
    }

    fn rebuild_filter(&self) {
        let query = unsafe { read_window_text(self.filter_edit) };
        let parsed = self.parsed.borrow();
        let indices = filter_blame_rows(&parsed.rows, &query);
        let len = indices.len();
        self.filtered_indices.replace(indices);
        self.scroll_row.set(0);
        self.selected_visible
            .set(if len > 0 { Some(0) } else { None });
        self.hovered_visible.set(None);
    }

    fn layout(&self) {
        let mut rect = RECT::default();
        // SAFETY: Valid popup HWND on UI thread.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rect);
        }
        let pad = self.px(16.0);
        let header_h = self.px(50.0);
        let col_hdr_h = self.px(26.0);
        let footer_h = self.px(36.0);

        let btn_h = self.px(28.0);
        let btn_y = (header_h - btn_h) / 2;
        let close_w = self.px(66.0);
        let copy_w = self.px(68.0);
        let filter_w = self.px(190.0).min((rect.right / 3).max(self.px(110.0)));
        let gap = self.px(8.0);

        let close_x = rect.right - pad - close_w;
        let copy_x = close_x - gap - copy_w;
        let filter_frame = RECT {
            left: (copy_x - gap - filter_w).max(pad + self.px(180.0)),
            top: btn_y,
            right: copy_x - gap,
            bottom: btn_y + btn_h,
        };
        self.filter_frame.set(filter_frame);
        self.table_rect.set(RECT {
            left: 1,
            top: header_h + col_hdr_h,
            right: (rect.right - 1).max(2),
            bottom: (rect.bottom - footer_h).max(header_h + col_hdr_h + 24),
        });

        let inset_x = self.px(8.0);
        let inset_y = self.px(5.0);
        // SAFETY: Valid owned child controls of blame popup.
        unsafe {
            if filter_frame.right - filter_frame.left > self.px(60.0) {
                let _ = MoveWindow(
                    self.filter_edit,
                    filter_frame.left + inset_x,
                    filter_frame.top + inset_y,
                    (filter_frame.right - filter_frame.left - inset_x * 2).max(20),
                    (filter_frame.bottom - filter_frame.top - inset_y * 2).max(16),
                    true,
                );
                let _ = ShowWindow(self.filter_edit, SW_SHOW);
            } else {
                let _ = ShowWindow(self.filter_edit, SW_HIDE);
            }
            let _ = MoveWindow(self.copy_btn, copy_x, btn_y, copy_w, btn_h, true);
            let _ = MoveWindow(self.close_btn, close_x, btn_y, close_w, btn_h, true);
            let _ = ShowWindow(self.copy_btn, SW_SHOW);
            let _ = ShowWindow(self.close_btn, SW_SHOW);
            let _ = ShowWindow(self.raw_edit, SW_HIDE);
        }
    }

    fn visible_row_capacity(&self) -> usize {
        let tr = self.table_rect.get();
        ((tr.bottom - tr.top) / self.row_height()).max(1) as usize
    }

    fn scroll_by(&self, delta: isize) {
        let total = self.filtered_indices.borrow().len();
        let cap = self.visible_row_capacity();
        let max_scroll = total.saturating_sub(cap);
        let current = self.scroll_row.get() as isize;
        let next = (current + delta).clamp(0, max_scroll as isize) as usize;
        if next != self.scroll_row.get() {
            self.scroll_row.set(next);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn select_and_reveal(&self, next_visible: usize) {
        let total = self.filtered_indices.borrow().len();
        if total == 0 {
            self.selected_visible.set(None);
            return;
        }
        let target = next_visible.min(total - 1);
        self.selected_visible.set(Some(target));
        let cap = self.visible_row_capacity();
        let mut scroll = self.scroll_row.get();
        if target < scroll {
            scroll = target;
        } else if target >= scroll + cap {
            scroll = target + 1 - cap;
        }
        self.scroll_row.set(scroll);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint_into(&self, hdc: HDC, rect: &RECT) {
        let palette = dialog_palette(self.dark.get());
        let dark = self.dark.get();
        let scale = self.scale();
        let pad = self.px(16.0);
        let header_h = self.px(50.0);
        let col_hdr_h = self.px(26.0);
        let footer_h = self.px(36.0);
        let table = self.table_rect.get();
        let parsed = self.parsed.borrow();
        let filtered = self.filtered_indices.borrow();

        // SAFETY: Valid memory or paint HDC and GDI handles owned by popup.
        unsafe {
            let bg = CreateSolidBrush(palette.surface);
            FillRect(hdc, rect, bg);
            let _ = DeleteObject(bg.into());

            // Header bar.
            let hdr_brush = CreateSolidBrush(palette.header);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: rect.right,
                    bottom: header_h,
                },
                hdr_brush,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom,
                },
                hdr_brush,
            );
            let _ = DeleteObject(hdr_brush.into());

            // Column header strip.
            let sub_brush = CreateSolidBrush(palette.raised);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h,
                    right: rect.right,
                    bottom: header_h + col_hdr_h,
                },
                sub_brush,
            );
            let _ = DeleteObject(sub_brush.into());

            // Dividers.
            let div = CreateSolidBrush(palette.divider);
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h - 1,
                    right: rect.right,
                    bottom: header_h,
                },
                div,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: header_h + col_hdr_h - 1,
                    right: rect.right,
                    bottom: header_h + col_hdr_h,
                },
                div,
            );
            FillRect(
                hdc,
                &RECT {
                    left: 0,
                    top: rect.bottom - footer_h,
                    right: rect.right,
                    bottom: rect.bottom - footer_h + 1,
                },
                div,
            );
            let _ = DeleteObject(div.into());

            // Header title, side pill, file path.
            SetBkMode(hdc, TRANSPARENT);
            let filter_frame = self.filter_frame.get();
            let title_max_x = (filter_frame.left - self.px(12.0)).max(pad + self.px(80.0));
            let prev_font = SelectObject(hdc, self.title_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut tr = RECT {
                left: pad,
                top: 0,
                right: pad + self.px(56.0),
                bottom: header_h,
            };
            let _ = draw_text_str(hdc, "Blame", &mut tr, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            SelectObject(hdc, prev_font);

            let mut cx = tr.right + self.px(4.0);
            if !parsed.side_label.is_empty() && cx + self.px(44.0) < title_max_x {
                let is_old = parsed.side_label.eq_ignore_ascii_case("old");
                let pill_text = if is_old { "Old" } else { "New" };
                let (pbg, pfg) = if is_old {
                    (palette.warn_bg, palette.warn_text)
                } else {
                    (palette.badge_bg, palette.badge_text)
                };
                let pw = draw_pill(
                    hdc,
                    self.label_font.get(),
                    cx,
                    header_h / 2,
                    pill_text,
                    (pbg, pfg),
                    scale,
                );
                cx += pw + self.px(10.0);
            }

            if !parsed.file.is_empty() && cx + self.px(40.0) < title_max_x {
                let prev_font = SelectObject(hdc, self.mono_font.get().into());
                SetTextColor(hdc, palette.muted);
                let label = if parsed.changelist.is_empty() {
                    parsed.file.clone()
                } else {
                    format!("{}  [{}]", parsed.file, parsed.changelist)
                };
                let mut fr = RECT {
                    left: cx,
                    top: 0,
                    right: title_max_x,
                    bottom: header_h,
                };
                let _ = draw_text_str(
                    hdc,
                    &label,
                    &mut fr,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
                SelectObject(hdc, prev_font);
            }

            // Filter rounded frame + placeholder text when empty.
            if filter_frame.right - filter_frame.left > self.px(60.0) {
                let focused = GetFocus() == self.filter_edit;
                draw_rounded_box(
                    hdc,
                    &filter_frame,
                    self.px(6.0),
                    palette.raised,
                    if focused {
                        palette.accent
                    } else {
                        palette.border
                    },
                );
            }

            // Column layout.
            let stripe_w = self.px(4.0);
            let col_sha_x = self.px(12.0);
            let col_sha_w = self.px(68.0);
            let col_author_x = col_sha_x + col_sha_w + self.px(8.0);
            let col_author_w = self.px(128.0);
            let col_date_x = col_author_x + col_author_w + self.px(8.0);
            let col_date_w = self.px(84.0);
            let col_line_x = col_date_x + col_date_w + self.px(8.0);
            let col_line_w = self.px(46.0);
            let col_code_x = col_line_x + col_line_w + self.px(14.0);
            let scrollbar_w = self.px(10.0);
            let col_code_right = (table.right - scrollbar_w - self.px(8.0)).max(col_code_x + 40);

            // Paint column headers.
            let prev_font = SelectObject(hdc, self.label_font.get().into());
            SetTextColor(hdc, palette.muted);
            for (title, x, w, right_align) in [
                ("COMMIT", col_sha_x, col_sha_w, false),
                ("AUTHOR", col_author_x, col_author_w, false),
                ("DATE", col_date_x, col_date_w, false),
                ("LINE", col_line_x, col_line_w, true),
                ("SOURCE", col_code_x, col_code_right - col_code_x, false),
            ] {
                let mut hr = RECT {
                    left: x,
                    top: header_h,
                    right: x + w,
                    bottom: header_h + col_hdr_h,
                };
                let align = if right_align { DT_RIGHT } else { DT_LEFT };
                let _ = draw_text_str(hdc, title, &mut hr, align | DT_VCENTER | DT_SINGLELINE);
            }
            SelectObject(hdc, prev_font);

            // Table body or empty/loading message.
            if let Some(message) = parsed.message.as_deref() {
                let prev_font = SelectObject(hdc, self.body_font.get().into());
                SetTextColor(hdc, palette.muted);
                let mut mr = RECT {
                    left: pad * 2,
                    top: table.top + self.px(32.0),
                    right: rect.right - pad * 2,
                    bottom: table.bottom - self.px(16.0),
                };
                let _ = draw_text_str(hdc, message, &mut mr, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(hdc, prev_font);
            } else if filtered.is_empty() {
                let prev_font = SelectObject(hdc, self.body_font.get().into());
                SetTextColor(hdc, palette.muted);
                let mut mr = RECT {
                    left: pad * 2,
                    top: table.top + self.px(32.0),
                    right: rect.right - pad * 2,
                    bottom: table.bottom - self.px(16.0),
                };
                let _ = draw_text_str(
                    hdc,
                    "No blame lines match the filter.",
                    &mut mr,
                    DT_LEFT | DT_SINGLELINE,
                );
                SelectObject(hdc, prev_font);
            } else {
                let row_h = self.row_height();
                let cap = self.visible_row_capacity();
                let scroll = self.scroll_row.get().min(filtered.len().saturating_sub(1));
                let selected = self.selected_visible.get();
                let hovered = self.hovered_visible.get();

                // Vertical separator between line number gutter and source code.
                let gutter_div = CreateSolidBrush(palette.divider);
                FillRect(
                    hdc,
                    &RECT {
                        left: col_code_x - self.px(7.0),
                        top: table.top,
                        right: col_code_x - self.px(6.0),
                        bottom: table.bottom,
                    },
                    gutter_div,
                );
                let _ = DeleteObject(gutter_div.into());

                for slot in 0..cap {
                    let vis_idx = scroll + slot;
                    let Some(&row_idx) = filtered.get(vis_idx) else {
                        break;
                    };
                    let row = &parsed.rows[row_idx];
                    let ry = table.top + (slot as i32) * row_h;
                    if ry + row_h > table.bottom {
                        break;
                    }
                    let row_rect = RECT {
                        left: table.left,
                        top: ry,
                        right: table.right - scrollbar_w,
                        bottom: ry + row_h,
                    };

                    let row_bg = if selected == Some(vis_idx) {
                        Some(palette.selected)
                    } else if hovered == Some(vis_idx) {
                        Some(palette.hover)
                    } else if vis_idx % 2 == 1 {
                        Some(palette.row_alt)
                    } else {
                        None
                    };
                    if let Some(bg_col) = row_bg {
                        let rb = CreateSolidBrush(bg_col);
                        FillRect(hdc, &row_rect, rb);
                        let _ = DeleteObject(rb.into());
                    }

                    // Commit color stripe.
                    let stripe_col = commit_stripe_color(&row.sha, row.uncommitted, dark);
                    let sb = CreateSolidBrush(stripe_col);
                    FillRect(
                        hdc,
                        &RECT {
                            left: table.left + self.px(3.0),
                            top: ry
                                + if row.same_commit_as_prev && slot > 0 {
                                    0
                                } else {
                                    2
                                },
                            right: table.left + self.px(3.0) + stripe_w,
                            bottom: ry + row_h,
                        },
                        sb,
                    );
                    let _ = DeleteObject(sb.into());

                    // Show commit/author/date on the first line of each commit block (or first visible row).
                    let show_meta = !row.same_commit_as_prev || slot == 0;
                    if show_meta {
                        let prev = SelectObject(hdc, self.mono_bold_font.get().into());
                        SetTextColor(
                            hdc,
                            if row.uncommitted {
                                palette.warn_text
                            } else {
                                stripe_col
                            },
                        );
                        let mut sr = RECT {
                            left: col_sha_x,
                            top: ry,
                            right: col_sha_x + col_sha_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.short_sha,
                            &mut sr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);

                        let prev = SelectObject(hdc, self.body_font.get().into());
                        SetTextColor(hdc, palette.muted);
                        let mut ar = RECT {
                            left: col_author_x,
                            top: ry,
                            right: col_author_x + col_author_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.author,
                            &mut ar,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                        );
                        let mut dr = RECT {
                            left: col_date_x,
                            top: ry,
                            right: col_date_x + col_date_w,
                            bottom: ry + row_h,
                        };
                        let _ = draw_text_str(
                            hdc,
                            &row.date,
                            &mut dr,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        SelectObject(hdc, prev);
                    }

                    // Line number + source code.
                    let prev = SelectObject(hdc, self.mono_font.get().into());
                    SetTextColor(hdc, palette.muted);
                    let mut lr = RECT {
                        left: col_line_x,
                        top: ry,
                        right: col_line_x + col_line_w,
                        bottom: ry + row_h,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &row.line,
                        &mut lr,
                        DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                    );

                    SetTextColor(hdc, palette.text);
                    let display_src = row.source.replace('\t', "    ");
                    let mut cr = RECT {
                        left: col_code_x,
                        top: ry,
                        right: col_code_right,
                        bottom: ry + row_h,
                    };
                    let _ = draw_text_str(
                        hdc,
                        &display_src,
                        &mut cr,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
                    );
                    SelectObject(hdc, prev);
                }

                // Minimalist scrollbar thumb.
                if filtered.len() > cap {
                    let track_h = (table.bottom - table.top - self.px(8.0)).max(24);
                    let thumb_h = ((cap as f32 / filtered.len() as f32) * track_h as f32)
                        .round()
                        .max(self.px(24.0) as f32) as i32;
                    let max_scroll = filtered.len().saturating_sub(cap).max(1);
                    let thumb_y = table.top
                        + self.px(4.0)
                        + ((scroll as f32 / max_scroll as f32) * (track_h - thumb_h) as f32).round()
                            as i32;
                    let thumb = RECT {
                        left: table.right - self.px(8.0),
                        top: thumb_y,
                        right: table.right - self.px(3.0),
                        bottom: thumb_y + thumb_h,
                    };
                    draw_rounded_box(hdc, &thumb, self.px(5.0), palette.border, palette.border);
                }
            }

            // Footer commit detail bar.
            let active_row = self
                .hovered_visible
                .get()
                .or_else(|| self.selected_visible.get())
                .and_then(|vis| filtered.get(vis).copied())
                .and_then(|idx| parsed.rows.get(idx));
            let detail_text = match active_row {
                Some(row) if row.uncommitted => {
                    format!("Line {}  |  Uncommitted in this source", row.line)
                }
                Some(row) => {
                    let email_part = if row.email.is_empty() {
                        String::new()
                    } else {
                        format!(" <{}>", row.email)
                    };
                    let summary_part = if row.summary.is_empty() {
                        String::new()
                    } else {
                        format!("  |  {}", row.summary)
                    };
                    format!(
                        "{}  |  {}{}{}  |  {}",
                        row.short_sha, row.author, email_part, summary_part, row.date
                    )
                }
                None => "Esc to close".to_owned(),
            };
            let count_text = if parsed.rows.is_empty() {
                String::new()
            } else if filtered.len() == parsed.rows.len() {
                format!("{} lines", parsed.rows.len())
            } else {
                format!("{} / {} lines", filtered.len(), parsed.rows.len())
            };
            let count_w = self.px(110.0);
            let prev = SelectObject(hdc, self.body_font.get().into());
            SetTextColor(hdc, palette.text);
            let mut dr = RECT {
                left: pad,
                top: rect.bottom - footer_h,
                right: rect.right - pad - count_w,
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                &detail_text,
                &mut dr,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SetTextColor(hdc, palette.muted);
            let mut cntr = RECT {
                left: rect.right - pad - count_w,
                top: rect.bottom - footer_h,
                right: rect.right - pad,
                bottom: rect.bottom,
            };
            let _ = draw_text_str(
                hdc,
                &count_text,
                &mut cntr,
                DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, prev);

            // Outer border.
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

    fn paint(&self, hdc: HDC) {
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

    fn draw_button(&self, dis: &DRAWITEMSTRUCT) {
        let palette = dialog_palette(self.dark.get());
        let is_copy = dis.CtlID == BLAME_COPY_CONTROL as u32;
        let pressed = (dis.itemState.0 & 1) != 0;
        let label = if is_copy {
            if self.copied_flash.get() {
                "Copied"
            } else {
                "Copy"
            }
        } else {
            "Close"
        };
        let fill = if pressed {
            palette.button_hover
        } else {
            palette.button_bg
        };
        let border = if is_copy && self.copied_flash.get() {
            palette.accent
        } else {
            palette.border
        };
        // SAFETY: Valid DRAWITEMSTRUCT HDC and RECT provided by WM_DRAWITEM.
        unsafe {
            let bg = CreateSolidBrush(palette.header);
            FillRect(dis.hDC, &dis.rcItem, bg);
            let _ = DeleteObject(bg.into());
            draw_rounded_box(dis.hDC, &dis.rcItem, self.px(6.0), fill, border);
            SetBkMode(dis.hDC, TRANSPARENT);
            let prev = SelectObject(dis.hDC, self.body_font.get().into());
            SetTextColor(
                dis.hDC,
                if is_copy && self.copied_flash.get() {
                    palette.badge_text
                } else {
                    palette.text
                },
            );
            let mut tr = dis.rcItem;
            let _ = draw_text_str(
                dis.hDC,
                label,
                &mut tr,
                windows::Win32::Graphics::Gdi::DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(dis.hDC, prev);
        }
    }

    fn request_close(&self) {
        // SAFETY: Valid owner frame HWND on UI thread.
        unsafe {
            SendMessageW(
                self.owner,
                WM_COMMAND,
                Some(WPARAM(CLOSE_REVIEW_COMMAND)),
                None,
            );
        }
    }
}

unsafe extern "system" fn blame_filter_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const BlamePopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = state.prev_filter_proc.get();
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u16;
                if vk == VK_ESCAPE.0 {
                    state.request_close();
                    return LRESULT(0);
                }
                if vk == VK_DOWN.0 {
                    let cur = state.selected_visible.get().unwrap_or(0);
                    state.select_and_reveal(cur.saturating_add(1));
                    return LRESULT(0);
                }
                if vk == VK_UP.0 {
                    let cur = state.selected_visible.get().unwrap_or(0);
                    state.select_and_reveal(cur.saturating_sub(1));
                    return LRESULT(0);
                }
            }
            windows::Win32::UI::WindowsAndMessaging::WM_SETFOCUS
            | windows::Win32::UI::WindowsAndMessaging::WM_KILLFOCUS => unsafe {
                let _ = InvalidateRect(Some(state.hwnd), None, false);
            },
            _ => {}
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn blame_button_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let parent =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetParent(hwnd) }.unwrap_or_default();
    let ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const BlamePopupState;
    if !ptr.is_null() {
        let state = unsafe { &*ptr };
        let prev = if hwnd == state.copy_btn {
            state.prev_copy_proc.get()
        } else {
            state.prev_close_proc.get()
        };
        if msg == WM_KEYDOWN && (wparam.0 as u16) == VK_ESCAPE.0 {
            state.request_close();
            return LRESULT(0);
        }
        if prev != 0 {
            let proc: WNDPROC = unsafe { std::mem::transmute(prev) };
            return unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) };
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn blame_dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe {
            &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
        };
        let slot = cs.lpCreateParams as *mut Option<Box<BlamePopupState>>;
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
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut BlamePopupState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &*ptr };

    match msg {
        WM_CREATE => {
            unsafe {
                let instance = GetModuleHandleW(None).unwrap_or_default();
                let hinst: HINSTANCE = instance.into();
                // Hidden read-only EDIT exists only under `test-probe` for live-probe harness reads.
                #[cfg(feature = "test-probe")]
                let raw_edit = CreateWindowExW(
                    Default::default(),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            (ES_MULTILINE | ES_READONLY) as u32,
                        ),
                    0,
                    0,
                    0,
                    0,
                    Some(hwnd),
                    Some(HMENU(REVIEW_TEXT_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                #[cfg(not(feature = "test-probe"))]
                let raw_edit = HWND::default();
                let filter_edit = CreateWindowExW(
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
                    160,
                    24,
                    Some(hwnd),
                    Some(HMENU(BLAME_FILTER_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let copy_btn = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Copy blame"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    68,
                    28,
                    Some(hwnd),
                    Some(HMENU(BLAME_COPY_CONTROL as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let close_btn = CreateWindowExW(
                    Default::default(),
                    w!("BUTTON"),
                    w!("Close"),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_OWNERDRAW as u32,
                        ),
                    0,
                    0,
                    66,
                    28,
                    Some(hwnd),
                    Some(HMENU(CLOSE_REVIEW_COMMAND as *mut c_void)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                (*ptr).raw_edit = raw_edit;
                (*ptr).filter_edit = filter_edit;
                (*ptr).copy_btn = copy_btn;
                (*ptr).close_btn = close_btn;
                if !filter_edit.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        filter_edit,
                        GWLP_WNDPROC,
                        blame_filter_subclass_proc as *const () as isize,
                    );
                    state.prev_filter_proc.set(prev);
                    let cue = wide_null("Filter author, commit, code...");
                    SendMessageW(
                        filter_edit,
                        windows::Win32::UI::Controls::EM_SETCUEBANNER,
                        Some(WPARAM(1)),
                        Some(LPARAM(cue.as_ptr() as isize)),
                    );
                }
                if !copy_btn.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        copy_btn,
                        GWLP_WNDPROC,
                        blame_button_subclass_proc as *const () as isize,
                    );
                    state.prev_copy_proc.set(prev);
                }
                if !close_btn.is_invalid() {
                    let prev = SetWindowLongPtrW(
                        close_btn,
                        GWLP_WNDPROC,
                        blame_button_subclass_proc as *const () as isize,
                    );
                    state.prev_close_proc.set(prev);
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
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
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
            let id = (wparam.0 & 0xFFFF) as isize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if id == BLAME_FILTER_CONTROL && code == EN_CHANGE {
                state.rebuild_filter();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                return LRESULT(0);
            }
            if code == 0 && id == CLOSE_REVIEW_COMMAND as isize {
                state.request_close();
                return LRESULT(0);
            }
            if code == 0 && id == BLAME_COPY_CONTROL {
                state.copied_flash.set(true);
                unsafe {
                    let _ =
                        PostMessageW(Some(state.owner), BLAME_COPY_MESSAGE, WPARAM(0), LPARAM(0));
                    let _ = InvalidateRect(Some(state.copy_btn), None, false);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                state.request_close();
                return LRESULT(0);
            }
            if vk == VK_DOWN.0 {
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_add(1));
                return LRESULT(0);
            }
            if vk == VK_UP.0 {
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_sub(1));
                return LRESULT(0);
            }
            if vk == VK_NEXT.0 {
                let cap = state.visible_row_capacity();
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_add(cap));
                return LRESULT(0);
            }
            if vk == VK_PRIOR.0 {
                let cap = state.visible_row_capacity();
                let cur = state.selected_visible.get().unwrap_or(0);
                state.select_and_reveal(cur.saturating_sub(cap));
                return LRESULT(0);
            }
            if vk == VK_HOME.0 {
                state.select_and_reveal(0);
                return LRESULT(0);
            }
            if vk == VK_END.0 {
                let total = state.filtered_indices.borrow().len();
                if total > 0 {
                    state.select_and_reveal(total - 1);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = state.px(560.0);
            mmi.ptMinTrackSize.y = state.px(320.0);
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
            let w = wr.right - wr.left;
            let h = wr.bottom - wr.top;
            let edge = state.px(6.0).max(5);
            let left = x < edge;
            let right = x >= w - edge;
            let top = y < edge;
            let bottom = y >= h - edge;
            if top && left {
                return LRESULT(HTTOPLEFT as isize);
            }
            if top && right {
                return LRESULT(HTTOPRIGHT as isize);
            }
            if bottom && left {
                return LRESULT(HTBOTTOMLEFT as isize);
            }
            if bottom && right {
                return LRESULT(HTBOTTOMRIGHT as isize);
            }
            if left {
                return LRESULT(HTLEFT as isize);
            }
            if right {
                return LRESULT(HTRIGHT as isize);
            }
            if top {
                return LRESULT(HTTOP as isize);
            }
            if bottom {
                return LRESULT(HTBOTTOM as isize);
            }
            let filter_outer = state.filter_frame.get();
            if y < state.px(50.0) && x < filter_outer.left {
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
            let table = state.table_rect.get();
            let new_hover = if pt_in_rect(&table, x, y) {
                let slot = ((y - table.top) / state.row_height()).max(0) as usize;
                let vis = state.scroll_row.get() + slot;
                if vis < state.filtered_indices.borrow().len() {
                    Some(vis)
                } else {
                    None
                }
            } else {
                None
            };
            if state.hovered_visible.replace(new_hover) != new_hover {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse.set(false);
            if state.hovered_visible.replace(None).is_some() {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let table = state.table_rect.get();
            if pt_in_rect(&table, x, y) {
                let slot = ((y - table.top) / state.row_height()).max(0) as usize;
                let vis = state.scroll_row.get() + slot;
                if vis < state.filtered_indices.borrow().len() {
                    state.selected_visible.set(Some(vis));
                    unsafe {
                        let _ = SetFocus(Some(hwnd));
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16 as i16) as i32;
            let lines = if delta > 0 { -3 } else { 3 };
            state.scroll_by(lines);
            LRESULT(0)
        }
        WM_CLOSE => {
            state.request_close();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                for (child, prev) in [
                    (state.filter_edit, state.prev_filter_proc.replace(0)),
                    (state.copy_btn, state.prev_copy_proc.replace(0)),
                    (state.close_btn, state.prev_close_proc.replace(0)),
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
                    &state.mono_bold_font,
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

pub(crate) struct BlameDialogPopup {
    pub(super) hwnd: HWND,
}

impl BlameDialogPopup {
    pub(crate) fn create(owner: HWND) -> windows::core::Result<Self> {
        // SAFETY: Registers popup class once and creates hidden resizable WS_POPUP owned by frame.
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let wc = WNDCLASSW {
                style: CS_DROPSHADOW,
                lpfnWndProc: Some(blame_dialog_wnd_proc),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: BLAME_DIALOG_CLASS,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let mut create_state = Some(Box::new(BlamePopupState {
                owner,
                hwnd: HWND::default(),
                raw_edit: HWND::default(),
                filter_edit: HWND::default(),
                copy_btn: HWND::default(),
                close_btn: HWND::default(),
                prev_filter_proc: Cell::new(0),
                prev_copy_proc: Cell::new(0),
                prev_close_proc: Cell::new(0),
                raw_text: RefCell::new(String::new()),
                parsed: RefCell::new(ParsedBlame::default()),
                filtered_indices: RefCell::new(Vec::new()),
                scroll_row: Cell::new(0),
                selected_visible: Cell::new(None),
                hovered_visible: Cell::new(None),
                copied_flash: Cell::new(false),
                dark: Cell::new(true),
                dpi: Cell::new(GetDpiForWindow(owner).max(96)),
                tracking_mouse: Cell::new(false),
                filter_frame: Cell::new(RECT::default()),
                table_rect: Cell::new(RECT::default()),
                title_font: Cell::new(HFONT::default()),
                body_font: Cell::new(HFONT::default()),
                label_font: Cell::new(HFONT::default()),
                mono_font: Cell::new(HFONT::default()),
                mono_bold_font: Cell::new(HFONT::default()),
                edit_brush: Cell::new(HBRUSH::default()),
            }));
            // Stack-slot ownership transfer prevents double-free if CreateWindowExW fails after WM_NCCREATE.
            let hwnd = CreateWindowExW(
                Default::default(),
                BLAME_DIALOG_CLASS,
                w!(""),
                WS_POPUP | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                900,
                560,
                Some(owner),
                None,
                Some(instance.into()),
                Some((&mut create_state as *mut Option<Box<BlamePopupState>>).cast::<c_void>()),
            )?;
            Ok(Self { hwnd })
        }
    }

    pub(crate) fn open(&self, dark: bool) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            let dpi = GetDpiForWindow(state.owner).max(96);
            let changed = state.dpi.replace(dpi) != dpi || state.dark.replace(dark) != dark;
            state.copied_flash.set(false);
            if changed || state.title_font.get().is_invalid() {
                state.recreate_resources();
            }
            apply_dwm_popup_chrome(self.hwnd, dark);

            let _ = SetWindowTextW(state.filter_edit, w!(""));
            if !IsWindowVisible(self.hwnd).as_bool() {
                let (x, y, w, h) =
                    center_in_owner_work_area(state.owner, state.px(920.0), state.px(560.0));
                SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
            }
            state.layout();
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetFocus(Some(self.hwnd));
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
        Ok(())
    }

    pub(crate) fn set_text(&self, text: &str) -> windows::core::Result<()> {
        if self.hwnd.is_invalid() {
            return Ok(());
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return Ok(());
            }
            let state = &*ptr;
            state.copied_flash.set(false);
            state.raw_text.replace(text.to_owned());
            let parsed = parse_blame_text(text);
            state.parsed.replace(parsed);
            state.rebuild_filter();
            if !state.raw_edit.is_invalid() {
                let wide = wide_null(text);
                SetWindowTextW(state.raw_edit, PCWSTR(wide.as_ptr()))?;
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        Ok(())
    }

    pub(crate) fn raw_text(&self) -> String {
        if self.hwnd.is_invalid() {
            return String::new();
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return String::new();
            }
            (*ptr).raw_text.borrow().clone()
        }
    }

    pub(crate) fn set_theme(&self, dark: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: Valid owned popup HWND on UI thread.
        unsafe {
            let ptr = GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) as *const BlamePopupState;
            if ptr.is_null() {
                return;
            }
            let state = &*ptr;
            state.dark.set(dark);
            state.recreate_resources();
            apply_dwm_popup_chrome(self.hwnd, dark);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub(crate) fn hide(&self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: Valid owned popup HWND.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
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
